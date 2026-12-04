//! Landing a run's work on its parent, and the branches a run keeps.

use super::{queue::Preview, *};

/// The plugin name of the intent a landing stores in its parent before
/// it changes anything ([`Host::land`]).
pub const LANDING_INTENT: &str = "landing-intent";

/// What a landing is about to do, stored first, so the next start can
/// finish a landing cut off by heiko closing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Intent {
    /// The child landing.
    pub(super) from: String,
    /// Its head as the landing read it: the restack's operation records
    /// what it did under it (`Repository::landed`).
    pub(super) child_head: String,
    pub(super) child_workspace: String,
    pub(super) parent_workspace: String,
    /// The restack failed: the landing did not happen, and the next
    /// start leaves it be.
    #[serde(default)]
    pub(super) cancelled: bool,
    /// The child goes on after it lands (ADR 0034): its workspace and
    /// head stay.
    #[serde(default)]
    pub(super) keep: bool,
    /// The repository it lands in, by id, when that is not the child's
    /// home but one it was allowed into (ADR 0075): the parent is that
    /// repository's main chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) repo: Option<String>,
}

/// A step of [`Host::land`] after which heiko may close, for tests that
/// cut a landing off there ([`Host::cut_landing_after`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandingStep {
    /// The intent is stored.
    Intent,
    /// The restack is done: the child's changes are on the parent.
    Restack,
    /// The links and the landing's record are stored.
    Record,
    /// The child's workspace is forgotten.
    Workspace,
}

impl LandingStep {
    pub const ALL: [Self; 4] =
        [Self::Intent, Self::Restack, Self::Record, Self::Workspace];

    pub(super) const fn to_u8(step: Option<Self>) -> u8 {
        match step {
            None => 0,
            Some(Self::Intent) => 1,
            Some(Self::Restack) => 2,
            Some(Self::Record) => 3,
            Some(Self::Workspace) => 4,
        }
    }
}

/// How [`Host::landing`] reads the parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reading {
    /// To land: both runs idle, and a main chat caught up with trunk
    /// first.
    Land,
    /// The landing card's preview: a running parent is read as it is;
    /// an idle main chat is caught up first, as a landing would be.
    Preview,
    /// The background forecast ([`Host::forecast_landing`]): it writes
    /// nothing, neither catching main up nor making a workspace, so it
    /// can run while the person works.
    Forecast,
}

/// What [`Host::land`], [`Host::preview_landing`] and
/// [`Host::forecast_landing`] work with.
pub(super) struct LandingPlan {
    pub(super) parent: RunId,
    pub(super) repository: Arc<dyn Repository>,
    /// The parent's workspace, where the landing runs.
    pub(super) parent_workspace: String,
    pub(super) child_workspace: String,
    /// The child's newest commit, from its head.
    pub(super) child_head: String,
    /// The repository, by id, when it is not the child's home.
    pub(super) repo: Option<String>,
}

impl LandingPlan {
    /// The landing of the child's newest commit on the parent, `onto`
    /// its head, landed when `confirm`.
    fn land(&self, onto: Onto, confirm: bool) -> Land {
        Land {
            child: self.child_head.clone(),
            workspace: self.parent_workspace.clone(),
            onto,
            confirm,
        }
    }
}

/// One repository a run lands in ([`Host::landing_targets`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingTarget {
    pub repo: RepoId,
    /// The name the repository is listed under.
    pub name: String,
    /// The run it lands on there: its parent, or the repository's main
    /// chat.
    pub on: RunId,
    /// The repository is the run's home.
    pub home: bool,
}

/// The latest link in `entries`, up to `seq` when given.
pub(super) fn last_link(
    entries: &[(i64, String)],
    seq: Option<i64>,
) -> Option<Link> {
    entries
        .iter()
        .filter(|(at, _)| seq.is_none_or(|seq| *at <= seq))
        .filter_map(|(_, body)| home_link(body))
        .next_back()
}

/// The link `body` holds, when it is of the run's home: one of a
/// repository the run entered since says where that repository's
/// commits are, not where the run's conversation forks.
pub(super) fn home_link(body: &str) -> Option<Link> {
    Link::parse(body).filter(|link| link.repo.is_none())
}

impl Host {
    /// Where `child` lands in its primary repository: its parent when
    /// forked, or its primary repository's trunk handle (`main_of`) when
    /// it is a top-level `Root` run (ADR 0076).
    pub(super) async fn land_target(
        &self,
        child: &RunId,
    ) -> anyhow::Result<RunId> {
        if self.is_main(child) {
            anyhow::bail!("{} has no parent", child.0);
        }
        match self.parent_of(child).await {
            Ok(parent) => Ok(parent),
            Err(_) => {
                let home = self.slot_of_run(child).await?;
                self.main_of(&home.name).await
            }
        }
    }

    /// [`Host::land_target`], without making the trunk handle: `None`
    /// for a top-level run of a repository that has none yet.
    pub(super) async fn known_land_target(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Option<RunId>> {
        if self.is_main(child) {
            anyhow::bail!("{} has no parent", child.0);
        }
        match self.parent_of(child).await {
            Ok(parent) => Ok(Some(parent)),
            Err(_) => {
                let home = self.slot_of_run(child).await?;
                Ok(self
                    .listed(&home.name)
                    .and_then(|listed| listed.main)
                    .map(|main| RunId(main.into())))
            }
        }
    }

    /// What landing `child` on its parent would do (ADR 0009): its
    /// changes as they would sit on the parent's stack, and the files
    /// that would conflict. Changes nothing.
    ///
    /// It works while the parent runs too: then it reads the parent as
    /// it is, without catching a main chat up with trunk. What it finds
    /// is what the person confirms when they land the child
    /// ([`Host::queue_landing`]).
    pub async fn preview_landing(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Landing> {
        let parent = self.land_target(child).await?;
        self.preview_landing_on(child, &parent).await
    }

    /// [`Host::preview_landing`] of `child` on `on`: its parent, or the
    /// main chat of another repository it works in (ADR 0075).
    pub async fn preview_landing_on(
        &self,
        child: &RunId,
        on: &RunId,
    ) -> anyhow::Result<Landing> {
        const MAX_PREVIEWS: usize = 128;
        let landing = self.land_dry_on(child, on, Reading::Preview).await?;
        let key = (child.clone(), on.clone());
        let mut previews = self.previews.lock().expect("not poisoned");
        if previews.len() >= MAX_PREVIEWS
            && !previews.contains_key(&key)
            && let Some(evict) = previews.keys().next().cloned()
        {
            previews.remove(&evict);
        }
        previews.insert(
            key,
            Preview {
                changes: landing.changes.len(),
                conflicts: landing.conflicts.clone(),
            },
        );
        Ok(landing)
    }

    /// What landing `child` would do, read as `reading` says, without
    /// landing it.
    pub(super) async fn land_dry(
        &self,
        child: &RunId,
        reading: Reading,
    ) -> anyhow::Result<Landing> {
        let parent = self.land_target(child).await?;
        self.land_dry_on(child, &parent, reading).await
    }

    /// [`Host::land_dry`] of `child` on `on`.
    pub(super) async fn land_dry_on(
        &self,
        child: &RunId,
        on: &RunId,
        reading: Reading,
    ) -> anyhow::Result<Landing> {
        let plan = self.landing(child, on, reading).await?;
        let onto = self.onto_of(&plan.parent);
        plan.repository.land(plan.land(onto, false)).await
    }

    /// Lands `child` on its parent (ADR 0009): restacks its changes onto
    /// the parent's newest commit, records them as links in the parent,
    /// and closes the child: its workspace goes, and so does its
    /// head. Both runs must be idle.
    ///
    /// Each step can be cut off by heiko closing, and the next start
    /// finishes it ([`Host::finish_landings`]): an intent is stored
    /// first, the restack is one jj operation that records what it did,
    /// and the steps after it find nothing to do when done before.
    pub async fn land(&self, child: &RunId) -> anyhow::Result<Landing> {
        let parent = self.land_target(child).await?;
        self.land_as(child, &parent, false, false).await
    }

    /// Lands `child` on `on`, the main chat of a repository it works in
    /// (ADR 0075), as [`Host::land`] lands it on its parent: its work in
    /// that repository goes onto that repository's trunk, and its
    /// workspace and head there go. It ends for good once it landed in
    /// every repository it works in; what it has in the others stays as
    /// it is, whatever this landing comes to.
    pub async fn land_on(
        &self,
        child: &RunId,
        on: &RunId,
    ) -> anyhow::Result<Landing> {
        self.land_as(child, on, false, false).await
    }

    /// Lands `child` on its parent as [`Host::land`] does, but the child
    /// goes on (ADR 0034): its workspace and head stay, its working
    /// copy moves onto the parent's new head with its changes, and it
    /// takes messages as before. A later landing brings what it did
    /// since. Both runs must be idle.
    pub async fn land_and_go_on(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Landing> {
        let parent = self.land_target(child).await?;
        self.land_as(child, &parent, false, true).await
    }

    /// Lands `child`, a chat whose turn just ended, when a plugin lets
    /// its repository's chats land by themselves (ADR 0034): it goes on
    /// ([`Host::land_and_go_on`]). The record of the landing, or `None`
    /// when it does not land now: no plugin lets it, it or its parent is
    /// going, it has nothing to land, or landing would conflict. Its next
    /// turn tries again.
    pub async fn land_itself(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Option<LandingRecord>> {
        if self.is_main(child)
            || self.is_sub_agent(child)
            || self.ending_of(child).await?.is_some()
        {
            return Ok(None);
        }
        let repo = self.slot_of_run(child).await?;
        let Some(dir) = self.workspace(child).await else {
            return Ok(None);
        };
        // Asked first: a chat that does not land by itself makes nothing
        // to land on, not the run trunk's landings go on (ADR 0076).
        if !self.lands_itself(&repo, &dir).await {
            return Ok(None);
        }
        let Ok(parent) = self.land_target(child).await else {
            return Ok(None);
        };
        // Its end went by: it stops in a moment.
        self.settle(child).await;
        if self.is_running(child) || self.is_running(&parent) {
            return Ok(None);
        }
        let state = self.repo_state(&repo.name);
        let _draining = state.draining.lock().await;
        let preview = self.land_dry(child, Reading::Forecast).await?;
        if preview.changes.is_empty() || !preview.conflicts.is_empty() {
            return Ok(None);
        }
        let landing = self.land_and_go_on(child).await?;
        self.landing_record(&parent, child, &landing).await
    }

    /// [`Host::land`]; `recovered` when heiko finishes, at start, a
    /// landing it was asked for before it closed, and `keep` when the
    /// child goes on ([`Host::land_and_go_on`]).
    async fn land_as(
        &self,
        child: &RunId,
        on: &RunId,
        recovered: bool,
        keep: bool,
    ) -> anyhow::Result<Landing> {
        let landing = self.land_locked(child, on, recovered, keep).await?;
        // The plugins hear that it landed there (ADR 0075).
        if let Ok(repo) = self.slot_of_run(on).await {
            self.note_landed(child, &repo.name).await;
        }
        self.tell_landed().await;
        Ok(landing)
    }

    /// [`Host::land_as`], while no run starts in the repository.
    async fn land_locked(
        &self,
        child: &RunId,
        on: &RunId,
        recovered: bool,
        keep: bool,
    ) -> anyhow::Result<Landing> {
        // No run starts while it lands: a main chat's turn would start
        // on the stack the landing rewrites.
        let state = self.repo_state_of(on).await?;
        let _starting = state.starting.lock().await;
        let plan = self.landing(child, on, Reading::Land).await?;
        let onto = self.onto_of(&plan.parent);
        let intent = Intent {
            from: child.0.to_string(),
            child_head: plan.child_head.clone(),
            child_workspace: plan.child_workspace.clone(),
            parent_workspace: plan.parent_workspace.clone(),
            cancelled: false,
            keep,
            repo: plan.repo.clone(),
        };
        self.store_intent(&plan.parent, &intent).await?;
        self.cut(LandingStep::Intent)?;
        let landed = plan.repository.land(plan.land(onto, true)).await;
        let landing = match landed {
            Ok(landing) => landing,
            // It did not land: the next start does not try again.
            Err(error) => {
                let cancelled = Intent {
                    cancelled: true,
                    ..intent
                };
                self.store_intent(&plan.parent, &cancelled).await?;
                return Err(error);
            }
        };
        self.cut(LandingStep::Restack)?;
        self.finish_landing(
            plan.repository.as_ref(),
            &plan.parent,
            &intent,
            &landing,
            recovered,
        )
        .await?;
        Ok(landing)
    }

    /// What a landing does after its restack, each step finding nothing
    /// to do when it was done before: records the landed changes as the
    /// parent's links with a record of the landing, then forgets the
    /// child's workspace and removes its head. A child that goes on
    /// keeps both, and its links do not name it: it did not end.
    async fn finish_landing(
        &self,
        repository: &dyn Repository,
        parent: &RunId,
        intent: &Intent,
        landing: &Landing,
        recovered: bool,
    ) -> anyhow::Result<LandingRecord> {
        let child = RunId(intent.from.as_str().into());
        let record = LandingRecord {
            from: intent.from.clone(),
            title: self.title_of(&child).await?,
            landing: landing.clone(),
            recovered,
            kept: intent.keep,
            repo: intent.repo.clone(),
        };
        if self
            .landing_record(parent, &child, landing)
            .await?
            .is_none()
        {
            // The landed changes join the parent's links, oldest first,
            // at the parent's latest turn, so forks, the compare view and
            // pull requests see them as the parent's own.
            let turn = self
                .link(parent, None)
                .await?
                .map_or(0, |(_, link)| link.turn);
            let mut entries = landing
                .changes
                .iter()
                .rev()
                .map(|change| {
                    let link = Link {
                        turn,
                        workspace: intent.parent_workspace.clone(),
                        commit_id: change.commit_id.clone(),
                        change_id: change.change_id.clone(),
                        changed: true,
                        // A sub-agent ends by the links it left; a chat
                        // that landed here from another repository
                        // ends by its landings' records.
                        from: (!intent.keep && intent.repo.is_none())
                            .then(|| intent.from.clone()),
                        snapshot: false,
                        repo: None,
                    };
                    Ok(Entry::Plugin {
                        plugin: WORKSPACE_PLUGIN.to_owned(),
                        body: serde_json::to_string(&link)?,
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            // And a record to draw the landing's card from, in history,
            // in the same write.
            entries.push(Entry::Plugin {
                plugin: LANDING_RECORD.to_owned(),
                body: serde_json::to_string(&record)?,
            });
            self.store
                .append_turn(&parent.0, &entries, TurnUsage::default())
                .await?;
            // The child that goes on keeps the card too, where it shows
            // what it landed.
            if intent.keep {
                self.store
                    .append_turn(
                        &child.0,
                        &[Entry::Plugin {
                            plugin: LANDING_RECORD.to_owned(),
                            body: serde_json::to_string(&record)?,
                        }],
                        TurnUsage::default(),
                    )
                    .await?;
            }
        }
        self.cut(LandingStep::Record)?;
        if intent.keep {
            return Ok(record);
        }
        // The child's changes live on the parent's stack now.
        let workspace = intent.child_workspace.clone();
        self.workspace_closed(&child, &repository.workspace_dir(&workspace))
            .await;
        repository
            .forget_workspaces(vec![workspace.clone()])
            .await?;
        let _ =
            tokio::fs::remove_dir_all(self.runs_dir().join(&workspace)).await;
        self.cut(LandingStep::Workspace)?;
        repository.forget_run(&child).await?;
        // Its workspace has the same name in each repository: the name
        // goes with the last.
        if self.ending_of(&child).await?.is_some() {
            self.session(&child, |run| run.workspace.take());
        }
        Ok(record)
    }

    /// Whether `child` landed on `on` for good already: `on` keeps the
    /// record of a landing it did not go on from.
    pub(super) async fn landed_on(
        &self,
        child: &RunId,
        on: &RunId,
    ) -> anyhow::Result<bool> {
        Ok(self
            .store
            .plugin_entries(&on.0, LANDING_RECORD)
            .await?
            .iter()
            .filter_map(|(_, body)| {
                serde_json::from_str::<LandingRecord>(body).ok()
            })
            .any(|record| *record.from == *child.0 && !record.kept))
    }

    /// All-or-nothing multi-repo landing (ADR 0076):
    ///
    /// 1. Skips untouched repositories (no unique commits).
    /// 2. Conflict-checks EVERY touched repository before advancing any
    ///    target (`main` bookmark for top-level runs or orphaned forks;
    ///    parent run's workspace for stacked forks).
    /// 3. If any touched repository has unconfirmed conflicts, aborts
    ///    without modifying any target.
    /// 4. Once all touched repositories are clean (or confirmed), lands
    ///    them together.
    pub async fn land_all_atomic(
        &self,
        child: &RunId,
        confirmed: &[String],
    ) -> anyhow::Result<Vec<(RepoId, Landing)>> {
        self.settle(child).await;
        if self.is_running(child) {
            anyhow::bail!("{} is still running; land once it stops", child.0);
        }
        let repo_ids = self.repos_of(child).await?;
        if repo_ids.is_empty() {
            return Ok(Vec::new());
        }
        let child_workspace = self.workspace_of(child).await?;
        // Stacked fork targets its parent run while parent is still open;
        // top-level Root runs (or orphaned forks) target each repo's trunk.
        let stacked_parent = match self.parent_of(child).await {
            Ok(parent) if self.ending_of(&parent).await?.is_none() => {
                self.settle(&parent).await;
                if self.is_running(&parent) {
                    anyhow::bail!(
                        "{} is still running; land once it stops",
                        parent.0
                    );
                }
                Some(parent)
            }
            _ => None,
        };

        // Phase 1: check every mounted repo for changes and conflicts BEFORE
        // advancing any target.
        struct Prepared {
            repo_id: RepoId,
            repo_name: String,
            repository: Arc<dyn heiko_ui_plugin::vcs::Repository>,
            parent_workspace: String,
            child_head: String,
            onto: heiko_ui_plugin::vcs::Onto,
        }
        let mut prepared = Vec::new();
        let mut conflicting: Vec<(String, Vec<String>)> = Vec::new();
        for repo_id in &repo_ids {
            let Some(name) = self.name_of(repo_id) else {
                continue;
            };
            let Some(slot) = self.slot(&name) else {
                continue;
            };
            let repository = slot.repository().await?;
            let child_head =
                match repository.newest(child, &child_workspace).await? {
                    Newest::Commit(head) => head,
                    Newest::Uncommitted => anyhow::bail!(
                        "{name} has uncommitted or oversized untracked files; \
                     commit or recover before landing"
                    ),
                };
            let (parent_workspace, onto) = match &stacked_parent {
                Some(parent) => (
                    self.workspace_of(parent).await?,
                    heiko_ui_plugin::vcs::Onto::Run(parent.clone()),
                ),
                None => {
                    let main_ws = repository.main_workspace().to_owned();
                    repository.catch_up(&main_ws).await?;
                    (main_ws, heiko_ui_plugin::vcs::Onto::Trunk)
                }
            };
            let preview = repository
                .land(heiko_ui_plugin::vcs::Land {
                    child: child_head.clone(),
                    workspace: parent_workspace.clone(),
                    onto: onto.clone(),
                    confirm: false,
                })
                .await?;
            if preview.changes.is_empty() {
                // Untouched repo: skip.
                continue;
            }
            let unconfirmed: Vec<String> = preview
                .conflicts
                .into_iter()
                .filter(|file| !confirmed.contains(file))
                .collect();
            if !unconfirmed.is_empty() {
                conflicting.push((name, unconfirmed));
            } else {
                prepared.push(Prepared {
                    repo_id: repo_id.clone(),
                    repo_name: name,
                    repository,
                    parent_workspace,
                    child_head,
                    onto,
                });
            }
        }
        if !conflicting.is_empty() {
            let detail: Vec<String> = conflicting
                .into_iter()
                .map(|(repo, files)| format!("{repo}: {}", files.join(", ")))
                .collect();
            anyhow::bail!(
                "Landing would conflict ({}); no repository was advanced",
                detail.join("; ")
            );
        }

        // Phase 2: all touched repositories are clean (or confirmed) — land
        // them together.
        let child_title = self.title_of(child).await.unwrap_or_default();
        let parent_turn = match &stacked_parent {
            Some(parent) => self
                .link(parent, None)
                .await?
                .map_or(0, |(_, link)| link.turn),
            None => 0,
        };
        let home_id = self.slot_of_run(child).await.ok().map(|s| s.id);
        let mut touched_ids = HashSet::new();
        let mut results = Vec::with_capacity(prepared.len());
        for item in prepared {
            touched_ids.insert(item.repo_id.clone());
            item.repository
                .ready_workspace(&item.parent_workspace)
                .await?;
            let landing = item
                .repository
                .land(heiko_ui_plugin::vcs::Land {
                    child: item.child_head,
                    workspace: item.parent_workspace.clone(),
                    onto: item.onto,
                    confirm: true,
                })
                .await?;
            if let Some(parent) = &stacked_parent {
                let is_home = home_id.as_ref() == Some(&item.repo_id);
                let mut entries: Vec<Entry> = landing
                    .changes
                    .iter()
                    .rev()
                    .filter_map(|change| {
                        let link = Link {
                            turn: parent_turn,
                            workspace: item.parent_workspace.clone(),
                            commit_id: change.commit_id.clone(),
                            change_id: change.change_id.clone(),
                            changed: true,
                            from: is_home.then(|| child.0.to_string()),
                            snapshot: false,
                            repo: (!is_home).then(|| item.repo_id.0.clone()),
                        };
                        Some(Entry::Plugin {
                            plugin: WORKSPACE_PLUGIN.to_owned(),
                            body: serde_json::to_string(&link).ok()?,
                        })
                    })
                    .collect();
                let record = LandingRecord {
                    from: child.0.to_string(),
                    title: child_title.clone(),
                    landing: landing.clone(),
                    recovered: false,
                    kept: false,
                    repo: (!is_home).then(|| item.repo_id.0.clone()),
                };
                entries.push(Entry::Plugin {
                    plugin: LANDING_RECORD.to_owned(),
                    body: serde_json::to_string(&record)?,
                });
                self.store
                    .append_turn(&parent.0, &entries, TurnUsage::default())
                    .await?;
            } else {
                self.note_landed(child, &item.repo_name).await;
            }
            let _ = item
                .repository
                .forget_workspaces(vec![child_workspace.clone()])
                .await;
            let _ = item.repository.forget_run(child).await;
            results.push((item.repo_id, landing));
        }

        // Clean up untouched mounted repositories and record empty landings
        // on `stacked_parent` so multi-repo fork completion (`Ending::Landed`)
        // resolves cleanly across all mounted repos.
        for repo_id in &repo_ids {
            if touched_ids.contains(repo_id) {
                continue;
            }
            if let Some(name) = self.name_of(repo_id)
                && let Some(slot) = self.slot(&name)
                && let Ok(repository) = slot.repository().await
            {
                let _ = repository
                    .forget_workspaces(vec![child_workspace.clone()])
                    .await;
                let _ = repository.forget_run(child).await;
            }
            if let Some(parent) = &stacked_parent {
                let is_home = home_id.as_ref() == Some(repo_id);
                let record = LandingRecord {
                    from: child.0.to_string(),
                    title: child_title.clone(),
                    landing: Landing {
                        head: String::new(),
                        changes: Vec::new(),
                        conflicts: Vec::new(),
                    },
                    recovered: false,
                    kept: false,
                    repo: (!is_home).then(|| repo_id.0.clone()),
                };
                self.store
                    .append_turn(
                        &parent.0,
                        &[Entry::Plugin {
                            plugin: LANDING_RECORD.to_owned(),
                            body: serde_json::to_string(&record)?,
                        }],
                        TurnUsage::default(),
                    )
                    .await?;
            }
        }

        if stacked_parent.is_none() {
            self.tell_landed().await;
        }
        self.session(child, |run| run.workspace.take());
        let _ =
            tokio::fs::remove_dir_all(self.runs_dir().join(&child_workspace))
                .await;

        // If the parent run already has open PRs (`In review`), push the
        // newly folded commits to its PR branches across all touched repos!
        if let Some(parent) = &stacked_parent
            && self.keeps_pushing(parent)
        {
            let _ = self.push_later_commits(parent).await;
        }
        Ok(results)
    }

    /// The repositories of `child`'s project it has mounted and never
    /// changed (ADR 0076): it has nothing to land there, and is as good
    /// as landed in them.
    pub async fn untouched_of(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Vec<RepoId>> {
        let home = self.slot_of_run(child).await?;
        let touched = super::history::touched_by(&self.store, &child.0).await?;
        Ok(self
            .others_of(child, &home)
            .await
            .into_iter()
            .map(|other| other.id)
            .filter(|id| !touched.contains(id.0.as_str()))
            .collect())
    }

    /// Where `child` lands: its parent across all touched repositories when
    /// stacked on another run, else each touched repository's trunk handle.
    pub async fn landing_targets(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Vec<LandingTarget>> {
        let home = self.slot_of_run(child).await?;
        let stacked_parent = self
            .parent_of(child)
            .await
            .ok()
            .filter(|parent| !self.is_main(parent));
        let parent = match &stacked_parent {
            Some(parent) => parent.clone(),
            None => match self.parent_of(child).await {
                Ok(parent) => parent,
                Err(_) => self.main_of(&home.name).await?,
            },
        };
        let mut targets = vec![LandingTarget {
            repo: home.id.clone(),
            name: home.name.clone(),
            on: parent,
            home: true,
        }];
        // Mounted and never changed (ADR 0076): nothing to land there.
        let touched = super::history::touched_by(&self.store, &child.0).await?;
        for other in self.others_of(child, &home).await {
            if !touched.contains(other.id.0.as_str()) {
                continue;
            }
            let on = match &stacked_parent {
                Some(parent) => parent.clone(),
                None => self.main_of(&other.name).await?,
            };
            targets.push(LandingTarget {
                repo: other.id,
                name: other.name,
                on,
                home: false,
            });
        }
        Ok(targets)
    }

    /// The repository `child` lands in when it lands on `on`, when that
    /// is not its home: `on` is then the main chat of a repository the
    /// child was allowed into.
    pub(super) async fn elsewhere(
        &self,
        child: &RunId,
        on: &RunId,
    ) -> anyhow::Result<Option<RepoSlot>> {
        if &self.land_target(child).await? == on {
            return Ok(None);
        }
        let home = self.slot_of_run(child).await?;
        let other = self.slot_of_run(on).await?;
        if !self.is_main(on)
            || !self
                .others_of(child, &home)
                .await
                .iter()
                .any(|known| known.id == other.id)
        {
            anyhow::bail!("{} does not land on {}", child.0, on.0);
        }
        Ok(Some(other))
    }

    /// The record `parent` keeps of `child`'s `landing`, once stored. A
    /// child that goes on lands more than once, each landing to its own
    /// head.
    async fn landing_record(
        &self,
        parent: &RunId,
        child: &RunId,
        landing: &Landing,
    ) -> anyhow::Result<Option<LandingRecord>> {
        Ok(self
            .store
            .plugin_entries(&parent.0, LANDING_RECORD)
            .await?
            .iter()
            .filter_map(|(_, body)| {
                serde_json::from_str::<LandingRecord>(body).ok()
            })
            .find(|record| {
                *record.from == *child.0 && record.landing.head == landing.head
            }))
    }

    async fn store_intent(
        &self,
        parent: &RunId,
        intent: &Intent,
    ) -> anyhow::Result<()> {
        self.store
            .append_turn(
                &parent.0,
                &[Entry::Plugin {
                    plugin: LANDING_INTENT.to_owned(),
                    body: serde_json::to_string(intent)?,
                }],
                TurnUsage::default(),
            )
            .await?;
        Ok(())
    }

    /// Stops a landing after `step`, as heiko closing there would, when a
    /// test asked for it ([`Host::cut_landing_after`]).
    fn cut(&self, step: LandingStep) -> anyhow::Result<()> {
        if self.cut_landing.load(std::sync::atomic::Ordering::Relaxed)
            == LandingStep::to_u8(Some(step))
        {
            anyhow::bail!("heiko closed after the landing's {step:?} step");
        }
        Ok(())
    }

    /// Makes every landing stop after `step`, as if heiko closed there:
    /// for tests of what the next start finishes. `None` lets landings
    /// run whole.
    pub fn cut_landing_after(&self, step: Option<LandingStep>) {
        self.cut_landing.store(
            LandingStep::to_u8(step),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    /// Finishes the landings heiko was in the middle of when it closed:
    /// for each stored intent with no record of its landing, a restack
    /// the checkout's operations show done is recorded and the child
    /// closed; one not done yet lands now. Returns the records of the
    /// landings it finished, each marked recovered, for their cards. A
    /// landing whose record was stored is done but for its workspace
    /// and head, which the sweep after takes.
    pub async fn finish_landings(&self) -> anyhow::Result<Vec<LandingRecord>> {
        let intents =
            self.store.plugin_entries_everywhere(LANDING_INTENT).await?;
        // The latest intent of each child, with the parent it is on.
        let mut latest: Vec<(RunId, Intent)> = Vec::new();
        for (parent, body) in intents {
            let Ok(intent) = serde_json::from_str::<Intent>(&body) else {
                continue;
            };
            latest.retain(|(_, known)| {
                known.from != intent.from || known.repo != intent.repo
            });
            latest.push((RunId(parent.into()), intent));
        }
        let mut finished = Vec::new();
        for (parent, intent) in latest {
            let child = RunId(intent.from.as_str().into());
            if intent.cancelled || self.ending_of(&child).await?.is_some() {
                continue;
            }
            // One of several repositories' landings, finished before:
            // only its workspace and head may be left, which the sweep
            // takes once the chat landed in all.
            if !intent.keep && self.landed_on(&child, &parent).await? {
                continue;
            }
            let finish = async {
                // In the parent's repository: the child's home, or one
                // it was allowed into, whose main chat the parent is.
                let slot = match &intent.repo {
                    Some(_) => self.slot_of_run(&parent).await?,
                    None => self.slot_of_run(&child).await?,
                };
                let repository = slot.repository().await?;
                match repository.landed(&intent.child_head).await? {
                    // A child that goes on and whose landing was recorded
                    // is done: nothing to finish, or to show again.
                    Some(landing)
                        if intent.keep
                            && self
                                .landing_record(&parent, &child, &landing)
                                .await?
                                .is_some() =>
                    {
                        Ok(None)
                    }
                    Some(landing) => self
                        .finish_landing(
                            repository.as_ref(),
                            &parent,
                            &intent,
                            &landing,
                            true,
                        )
                        .await
                        .map(Some),
                    None => {
                        let landing = self
                            .land_as(&child, &parent, true, intent.keep)
                            .await?;
                        self.landing_record(&parent, &child, &landing)
                            .await?
                            .map(Some)
                            .ok_or_else(|| {
                                anyhow::anyhow!("The landing left no record")
                            })
                    }
                }
            };
            match finish.await {
                Ok(Some(record)) => finished.push(record),
                Ok(None) => {}
                Err(error) => eprintln!(
                    "heiko-ui: cannot finish the landing of {}: {error:#}",
                    child.0
                ),
            }
        }
        Ok(finished)
    }

    /// Starts `run`'s next turn itself, with `prompt`: the turn that
    /// resolves a landing's conflicts (ADR 0014), on the model the run
    /// was on.
    pub async fn start_resolving(
        &self,
        run: &RunId,
        prompt: &str,
    ) -> anyhow::Result<()> {
        let choice = self.session_of(run).choice.unwrap_or_else(|| {
            ModelChoice::new(self.default_model(), Effort::Auto)
        });
        let resumer = if self.is_main(run) {
            Resumer::Resolving
        } else {
            Resumer::Heiko
        };
        self.resume_as(run, Prompt::new(prompt), &choice, resumer)
            .await
    }

    /// Records `child`, under `parent`, as dropped: it takes no more
    /// messages, and heiko's next start sweeps what it left (`Host::sweep`).
    pub(super) async fn record_dropped(
        &self,
        child: &RunId,
        parent: &RunId,
    ) -> anyhow::Result<()> {
        self.store
            .append_turn(
                &child.0,
                &[Entry::Plugin {
                    plugin: DROPPED_RECORD.to_owned(),
                    body: serde_json::to_string(&serde_json::json!({
                        "parent": parent.0.to_string(),
                    }))?,
                }],
                TurnUsage::default(),
            )
            .await?;
        Ok(())
    }

    /// Drops `child`: abandons its own changes, the ones its parent does
    /// not have, and closes it like a landing does (ADR 0009). Both runs
    /// must be idle. The operation log keeps what was abandoned.
    pub async fn drop_child(&self, child: &RunId) -> anyhow::Result<()> {
        let parent = self.land_target(child).await?;
        for run in [child, &parent] {
            if self.is_running(run) {
                anyhow::bail!(
                    "{} is still running; drop it once it stops",
                    run.0
                );
            }
        }
        let home = self.slot_of_run(child).await?;
        let repository = home.repository().await?;
        // What it has in the other repositories it works in goes too,
        // but where it landed already.
        let mut elsewhere = Vec::new();
        for other in self.others_of(child, &home).await {
            let main = self.main_of(&other.name).await?;
            if self.is_running(&main) {
                anyhow::bail!(
                    "{} is still running; drop it once it stops",
                    main.0
                );
            }
            if !self.landed_on(child, &main).await? {
                elsewhere.push(other);
            }
        }
        let landed_home = self.landed_on(child, &parent).await?;
        // The record first: once it is stored the chat takes no more
        // messages, and should heiko close before the rest is done, its
        // start finishes it (`Host::sweep`).
        let ending = self.ending_of(child).await?;
        if let Some(Ending::Landed { .. } | Ending::Merged { .. }) = ending {
            anyhow::bail!("{} landed already; it cannot be dropped", child.0);
        }
        if ending.is_none() {
            self.record_dropped(child, &parent).await?;
        }
        // A main chat catches up with trunk first, as for a landing, and
        // keeps what its working copy stands on: its commits that an
        // update moved trunk past are its own, not the child's.
        let workspace = match self.session(child, |run| run.workspace.take()) {
            Some(name) => Some(name),
            None => self
                .link(child, None)
                .await?
                .map(|(_, link)| link.workspace),
        };
        for other in elsewhere {
            let theirs = other.repository().await?;
            theirs.catch_up(theirs.main_workspace()).await?;
            if let Some(name) = &workspace {
                self.workspace_closed(child, &theirs.workspace_dir(name))
                    .await;
            }
            theirs
                .discard(Discard {
                    run: child.clone(),
                    onto: Onto::Trunk,
                    workspace: workspace.clone(),
                })
                .await?;
        }
        // What landed at home is its parent's now: nothing of it goes.
        if landed_home {
            return Ok(());
        }
        if self.is_main(&parent) {
            repository.catch_up(repository.main_workspace()).await?;
        }
        let onto = self.onto_of(&parent);
        if let Some(name) = &workspace {
            self.workspace_closed(child, &repository.workspace_dir(name))
                .await;
        }
        repository
            .discard(Discard {
                run: child.clone(),
                onto,
                workspace: workspace.clone(),
            })
            .await?;
        if let Some(name) = &workspace {
            let _ = tokio::fs::remove_dir_all(self.runs_dir().join(name)).await;
        }
        Ok(())
    }

    /// The run `child` was forked from or called by.
    pub(super) async fn parent_of(
        &self,
        child: &RunId,
    ) -> anyhow::Result<RunId> {
        let record = self
            .store
            .run(&child.0)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {}", child.0))?;
        match record.kind {
            RunKind::Fork { parent, .. } | RunKind::Subagent { parent, .. } => {
                Ok(RunId(parent.into()))
            }
            RunKind::Root => anyhow::bail!("{} has no parent", child.0),
        }
    }

    /// The workspace `run` works in: as this session knows it, or as its
    /// latest link says.
    pub(super) async fn workspace_of(
        &self,
        run: &RunId,
    ) -> anyhow::Result<String> {
        match self.session_of(run).workspace {
            Some(name) => Ok(name),
            None => self
                .link(run, None)
                .await?
                .map(|(_, link)| link.workspace)
                .ok_or_else(|| {
                    anyhow::anyhow!("{} has not finished a turn", run.0)
                }),
        }
    }

    /// Everything landing `child` needs, once both runs are idle; to
    /// read it without landing (a preview or a forecast), the parent may
    /// be running.
    ///
    /// `on` is the run it lands on: its parent, in its home, or the
    /// main chat of another repository it works in (ADR 0075).
    pub(super) async fn landing(
        &self,
        child: &RunId,
        on: &RunId,
        reading: Reading,
    ) -> anyhow::Result<LandingPlan> {
        let parent = on.clone();
        let elsewhere = self.elsewhere(child, on).await?;
        match self.ending_of(child).await? {
            None => {}
            Some(Ending::Landed { .. } | Ending::Merged { .. }) => {
                anyhow::bail!("{} landed already", child.0)
            }
            Some(Ending::Dropped) => {
                anyhow::bail!("{} was dropped; it cannot land", child.0)
            }
        }
        // A chat that works in several repositories lands once in each.
        if reading != Reading::Forecast
            && self.landed_on(child, &parent).await?
        {
            anyhow::bail!(
                "{} landed in {} already",
                child.0,
                self.slot_of_run(&parent).await?.name
            );
        }
        for run in [child, &parent] {
            self.settle(run).await;
        }
        // A preview reads a running parent as it is.
        let parent_busy = self.is_running(&parent);
        for run in [Some(child), (reading == Reading::Land).then_some(&parent)]
            .into_iter()
            .flatten()
        {
            if self.is_running(run) {
                anyhow::bail!("{} is still running; land once it stops", run.0);
            }
        }
        let repository = match &elsewhere {
            Some(other) => other.repository().await?,
            None => self.slot_of_run(child).await?.repository().await?,
        };
        let child_workspace = self.workspace_of(child).await?;
        let parent_workspace = match self.workspace_of(&parent).await {
            // A main chat works in its repository's main workspace.
            _ if self.is_main(&parent) => {
                let name = repository.main_workspace().to_owned();
                self.session(&parent, |run| run.workspace = Some(name.clone()));
                name
            }
            Ok(name) => {
                // Opening a workspace that is gone would make a new one
                // on trunk; landing there would lose the parent's work.
                if !repository.workspaces().await?.contains(&name) {
                    anyhow::bail!("The parent's workspace is gone");
                }
                name
            }
            Err(error) => return Err(error),
        };
        // A main chat takes landings on trunk as it is now. The catch-up
        // may restack the child, so its head is read after it.
        let writes = reading != Reading::Forecast;
        if self.is_main(&parent) && !parent_busy && writes {
            repository.catch_up(&parent_workspace).await?;
        }
        // A completed run may have failed its final commit. Do not land
        // only its earlier commits and then delete the remaining edits.
        // Open the existing workspace, never recreate a missing one. A
        // child that never committed and ended no turn with a snapshot
        // lands with nothing in it, as `wait` lands it.
        let child_head = match repository
            .newest(child, &child_workspace)
            .await?
        {
            Newest::Commit(head) => head,
            Newest::Uncommitted => anyhow::bail!(
                "The child has uncommitted or oversized untracked files; its workspace \
                     is retained. Commit or recover its work before landing."
            ),
        };
        // A reading that writes makes the parent's workspace when it is
        // not there: a main chat's, on trunk.
        if !parent_busy && writes {
            repository.ready_workspace(&parent_workspace).await?;
        }
        Ok(LandingPlan {
            parent,
            repository,
            parent_workspace,
            child_workspace,
            child_head,
            repo: elsewhere.map(|other| other.id.0),
        })
    }

    /// Keeps `run`, a branch of a fork, and removes the workspaces of the
    /// other branches that are not running: the run it was forked from,
    /// and its other forks. Their commits stay in the checkout.
    pub async fn keep_branch(&self, run: &RunId) -> anyhow::Result<()> {
        let repository = self.slot_of_run(run).await?.repository().await?;
        let store = &self.store;
        let kept = run.0.to_string();
        let running: Vec<String> = self
            .runs
            .lock()
            .expect("not poisoned")
            .keys()
            .map(|run| run.0.to_string())
            .collect();
        let record = store
            .run(&kept)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {kept}"))?;
        let RunKind::Fork { parent, .. } = record.kind else {
            return Ok(());
        };
        let family: Vec<String> = store
            .recent_runs(1000)
            .await?
            .into_iter()
            .filter(|other| {
                other.id == parent
                    || matches!(&other.kind, RunKind::Fork { parent: p, .. } if *p == parent)
            })
            .map(|other| other.id)
            .filter(|id| *id != kept && !running.contains(id))
            .collect();
        for other in family {
            let entries =
                store.plugin_entries(&other, WORKSPACE_PLUGIN).await?;
            let names: Vec<String> = entries
                .iter()
                .filter_map(|(_, body)| home_link(body))
                .map(|link| link.workspace)
                .collect();
            repository.forget_workspaces(names).await?;
            let mut elsewhere: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            for (_, body) in &entries {
                if let Some(link) = Link::parse(body)
                    && let Some(repo) = link.repo
                {
                    elsewhere.entry(repo).or_default().push(link.workspace);
                }
            }
            for (repo, names) in elsewhere {
                if let Some(slot) = self.slot_by_id(&repo) {
                    slot.repository().await?.forget_workspaces(names).await?;
                }
            }
        }
        Ok(())
    }
}
