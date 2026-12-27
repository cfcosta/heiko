//! What the host finishes as it starts, for what the last heiko left
//! when it closed: workspaces and heads no open run owns.

use std::collections::BTreeSet;

use heiko_ui_plugin::vcs::{Held, Keep, Owner, Standing};
use heiko_ui_state::queue::{SubAgentEnd, Waiting};

use super::{
    landing::Reading,
    queue::{Lane, Record},
    *,
};

/// Whether `dir` is a project workspace whose repository mounts all
/// lead nowhere: it mounts at least one, and each one's workspace is
/// gone. A plain workspace, which mounts none, is not one.
async fn mounts_gone(dir: &Path) -> bool {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return false;
    };
    let mut mounts = 0;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(kind) = entry.file_type().await else {
            return false;
        };
        if !kind.is_symlink() {
            continue;
        }
        // Followed: a mount whose workspace is gone does not exist.
        if tokio::fs::try_exists(entry.path()).await.unwrap_or(true) {
            return false;
        }
        mounts += 1;
    }
    mounts > 0
}

/// What the store says of every run, for deciding what a sweep keeps.
struct Runs {
    records: Vec<heiko_store::RunRecord>,
    /// How each run started, by id: its repository and workspace.
    tags: HashMap<String, HostRecord>,
    /// The workspaces each run's own links name, by id.
    linked: HashMap<String, BTreeSet<String>>,
    endings: HashMap<String, Ending>,
}

async fn runs(store: &Store, listed: &HashSet<String>) -> anyhow::Result<Runs> {
    // How each started, with every repository it works in by now.
    let tags = stored_tags(store).await?;
    let mut linked: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (run, body) in store.plugin_entries_everywhere(WORKSPACE_PLUGIN).await?
    {
        if let Some(link) = Link::parse(&body) {
            linked.entry(run).or_default().insert(link.workspace);
        }
    }
    Ok(Runs {
        records: store.retained_runs().await?,
        tags,
        linked,
        endings: endings(store, Some(listed)).await?,
    })
}

/// Where a run stands for a sweep (`Repository::sweep`):
///
/// - a run going on in this process, or under one that is, keeps what
///   it has;
/// - a chat that landed lets its workspaces and head go, and one
///   that was dropped its commits too;
/// - any other chat is open, whatever its status, and keeps them: a
///   chat that finished but has not landed, failed, or was cut off can
///   go on;
/// - a sub-agent that failed, was cancelled or was cut off by heiko
///   closing is discarded, as its call would have done; one that
///   finished keeps what it has, as a call keeps a workspace it could
///   not finalize for recovery.
fn standing(
    kind: &RunKind,
    status: Status,
    ending: Option<&Ending>,
    live: bool,
) -> Standing {
    if live {
        return Standing::Kept;
    }
    match (ending, kind, status) {
        (Some(Ending::Landed { .. } | Ending::Merged { .. }), _, _) => {
            Standing::Landed
        }
        (Some(Ending::Dropped), _, _) => Standing::Discarded,
        (
            None,
            RunKind::Subagent { .. },
            Status::Failed
            | Status::Cancelled
            | Status::Running
            | Status::Interrupted,
        ) => Standing::Discarded,
        (None, _, _) => Standing::Kept,
    }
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
        if record.status != Status::Interrupted {
            anyhow::bail!("{} was not cut off by heiko closing", run.0);
        }
        // Its call is gone: a sub-agent cut off is dropped at start.
        if let RunKind::Subagent { .. } = record.kind {
            anyhow::bail!(
                "A sub-agent cut off by heiko closing does not go on; its \
                 caller can spawn another"
            );
        }
        let choice = self.session_of(run).choice.unwrap_or_else(|| {
            ModelChoice::new(record.model.clone(), Effort::Medium)
        });
        self.resume_by_heiko(run, CUT_OFF, &choice).await
    }

    /// Finishes what the last heiko left as it closed, before updates move
    /// trunk.
    ///
    /// Landings cut off are finished first, then the sweep takes what
    /// no open run owns, and the sub-agents that finished unheard join
    /// their caller's queue. Returns the landings finished, for their
    /// cards.
    pub async fn recover(&self) -> anyhow::Result<Vec<LandingRecord>> {
        let finished = self.finish_landings().await?;
        self.sweep().await?;
        self.queue_unheard_sub_agents().await?;
        Ok(finished)
    }

    /// Puts in each caller's queue the sub-agents that finished before
    /// heiko closed but whose end it never took (ADR 0026): as if heiko had
    /// not closed, they land as the queue drains, and heiko's turn on the
    /// caller reports them. One the queue ever held, one that landed or
    /// was dropped, and one this session follows are left alone.
    pub(super) async fn queue_unheard_sub_agents(&self) -> anyhow::Result<()> {
        // Every run the store keeps, sub-agents with them: the latest
        // runs leave sub-agents out.
        let mut callers: Vec<RunId> = Vec::new();
        for record in self.store.retained_runs().await? {
            if let RunKind::Subagent { parent, .. } = record.kind {
                let parent = RunId(parent.into());
                if !callers.contains(&parent) {
                    callers.push(parent);
                }
            }
        }
        for main in callers {
            let state = self.repo_state_of(&main).await?;
            let _draining = state.draining.lock().await;
            let heard: HashSet<String> =
                self.store
                    .plugin_entries(&main.0, QUEUE_PLUGIN)
                    .await?
                    .iter()
                    .filter_map(|(_, body)| serde_json::from_str(body).ok())
                    .filter_map(|record: Record| match record {
                        Record::Queued(waiting) => Some(waiting.run),
                        Record::Previewed { run, .. }
                        | Record::Left { run } => Some(run),
                        _ => None,
                    })
                    .collect();
            for record in self.store.subagents(&main.0).await? {
                let child = RunId(record.id.as_str().into());
                let finished =
                    matches!(record.status, Status::Done | Status::Limit);
                if !finished
                    || heard.contains(&record.id)
                    || self.is_sub_agent(&child)
                    || self.ending_of(&child).await?.is_some()
                {
                    continue;
                }
                let title = self.title_of(&child).await?;
                let (changes, conflicts) = self
                    .land_dry(&child, Reading::Forecast)
                    .await
                    .map(|landing| (landing.changes.len(), landing.conflicts))
                    .unwrap_or_default();
                let actions = self
                    .with_lane(&main, |lane: &mut Lane| {
                        lane.queue(Waiting {
                            run: child.0.to_string(),
                            title,
                            changes,
                            conflicts,
                            confirmed: Vec::new(),
                            sub_agent: Some(SubAgentEnd::default()),
                        })
                    })
                    .await?;
                self.perform(&main, actions).await?;
            }
        }
        Ok(())
    }

    /// Sweeps every listed repository's checkout of the workspaces and
    /// heads no open run owns (`Repository::sweep`): those of runs
    /// gone, landed, dropped, or of sub-agents that failed or were cut
    /// off, whose commits go too. The default workspace and the
    /// workspaces of open chats stay.
    pub async fn sweep(&self) -> anyhow::Result<()> {
        // No run starts while the sweep reads what the checkouts hold and
        // who owns it: every repository's, locked in deterministic sorted
        // RepoId order so multi-repo landings and sweeps never deadlock.
        let slots = self.catalog_state().repos.clone();
        let slot_ids: Vec<RepoId> =
            slots.iter().map(|slot| slot.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&slot_ids).await;
        // Complete any interrupted cross-repo Workspace move/extract/fork
        // journals idempotently BEFORE reconciling megamerges or sweeping.
        self.recover_pending_workspace_ops().await?;
        // Reconcile active projects' megamerge parents onto still-kept Root
        // runs BEFORE `Repository::sweep` calls `abandon_beyond` on any
        // crashed/discarded runs (ADR 0078 §3).
        self.reconcile_megamerges_before_sweep_locked().await?;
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
        let runs = runs(&self.store, &self.listed_repo_ids()).await?;
        let protected_megamerges: BTreeSet<String> = self
            .catalog_state()
            .list
            .projects
            .iter()
            .filter(|project| !project.hidden)
            .map(|project| megamerge_workspace_name(&project.id))
            .collect();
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
            let mut kept_workspaces = live_workspaces.clone();
            kept_workspaces.extend(protected_megamerges.iter().cloned());
            owners.push(Owner {
                run: String::new(),
                standing: Standing::Kept,
                workspaces: kept_workspaces,
                keep: Keep::Workspace(main.to_owned()),
            });
            // A run of this session may be making a sub-agent's
            // workspace, named after its own, before the store has the
            // sub-agent, and active projects own their always-on
            // `heiko-megamerge-<project-id>` workspaces (ADR 0078): those
            // are not swept.
            let workspaces = sweepable_workspaces(
                holds.workspaces,
                &live_workspaces,
                &protected_megamerges,
            );
            let holds = Held {
                workspaces,
                heads: holds.heads,
            };
            repository.sweep(owners, holds).await?;
        }
        // A project workspace (ADR 0076) whose every mount the sweeps
        // took goes too: nothing in it is a run's any more.
        if let Ok(mut entries) = tokio::fs::read_dir(self.runs_dir()).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                if mounts_gone(&entry.path()).await {
                    let _ = tokio::fs::remove_dir_all(entry.path()).await;
                }
            }
        }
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
        let workspaces_of = |run: &str| -> Vec<String> {
            let tagged = runs
                .tags
                .get(run)
                .and_then(|tag| tag.workspace.as_deref())
                .and_then(|dir| Path::new(dir).file_name())
                .map(|name| name.to_string_lossy().into_owned());
            tagged
                .into_iter()
                .chain(runs.linked.get(run).into_iter().flatten().cloned())
                .filter(|name| name != main)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        let mut owners = Vec::new();
        for record in &runs.records {
            let Some(tag) = runs.tags.get(&record.id) else {
                continue;
            };
            // A run owns a workspace and a head in each repository it
            // works in.
            let home = tag.repos.first() == Some(repo);
            if !tag.repos.contains(repo) {
                continue;
            }
            let parent = match &record.kind {
                RunKind::Fork { parent, .. }
                | RunKind::Subagent { parent, .. } => Some(parent.clone()),
                RunKind::Root => None,
            };
            // A sub-agent of a run going on is that run's.
            let live = live.contains(&record.id)
                || parent.as_ref().is_some_and(|parent| live.contains(parent));
            // A fork or sub-agent stands on its parent's work at home;
            // elsewhere, and a top-level run, on the default workspace.
            let keep = match &parent {
                Some(parent) if home => {
                    Keep::Run(RunId(parent.as_str().into()))
                }
                _ => Keep::Workspace(main.to_owned()),
            };
            owners.push(Owner {
                run: record.id.clone(),
                standing: standing(
                    &record.kind,
                    record.status,
                    runs.endings.get(&record.id),
                    live,
                ),
                workspaces: workspaces_of(&record.id),
                keep,
            });
        }
        owners
    }
}

/// Filters `held_workspaces` before handing [`Held`] to `Repository::sweep`,
/// protecting workspaces being spawned as sub-agents of `live_workspaces`
/// (`<live>-sub-*`) and active projects' always-on megamerge workspaces
/// (`heiko-megamerge-<project-id>`, ADR 0078).
fn sweepable_workspaces(
    held_workspaces: Vec<String>,
    live_workspaces: &[String],
    protected_megamerges: &BTreeSet<String>,
) -> Vec<String> {
    held_workspaces
        .into_iter()
        .filter(|name| {
            !protected_megamerges.contains(name)
                && !live_workspaces
                    .iter()
                    .any(|live| name.starts_with(&format!("{live}-sub-")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweepable_workspaces_protects_active_project_megamerges_and_live_subagents()
     {
        let active_a = ProjectId("proj-alpha".into());
        let active_b = ProjectId("proj-beta".into());
        let removed = ProjectId("proj-removed".into());
        let protected: BTreeSet<String> = [&active_a, &active_b]
            .into_iter()
            .map(megamerge_workspace_name)
            .collect();
        let live = vec!["fix-auth-1a2b".to_owned()];
        let held = vec![
            megamerge_workspace_name(&active_a),
            megamerge_workspace_name(&active_b),
            megamerge_workspace_name(&removed),
            "fix-auth-1a2b-sub-0".to_owned(),
            "old-finished-ws-9f8e".to_owned(),
        ];

        let remaining = sweepable_workspaces(held, &live, &protected);
        assert_eq!(
            remaining,
            vec![
                "heiko-megamerge-proj-removed".to_owned(),
                "old-finished-ws-9f8e".to_owned(),
            ]
        );
    }
}
