//! Stored runs, read back as views.

use super::*;
use crate::view::ChildRun;

/// One stored run, rebuilt as the interface shows it.
pub(super) async fn stored_view(
    store: &Store,
    record: &heiko_store::RunRecord,
) -> anyhow::Result<RunView> {
    // The messages, and in place among them what plugins recorded: the
    // effort each message ran at, the checks and verdicts on the calls.
    let timeline: Vec<Stored> = store
        .timeline(&record.id)
        .await?
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Message { body, .. } => {
                serde_json::from_str(&body).ok().map(Stored::Message)
            }
            Entry::Plugin { plugin, body }
                if plugin == LANDING_RECORD
                    || plugin == crate::view::HEIKO_MESSAGE_RECORD
                    || crate::plugins::registry().get(&plugin).is_some() =>
            {
                serde_json::from_str(&body)
                    .ok()
                    .map(|body| Stored::Record { plugin, body })
            }
            // A rewrite carries its plugin's details, and what it did.
            Entry::Context {
                plugin,
                body,
                stats,
                ..
            } => serde_json::from_str(&body)
                .ok()
                .map(|body| Stored::Rewrite {
                    plugin,
                    body,
                    idle: stats.as_ref().is_some_and(|stats| {
                        stats.trigger
                            == heiko_agent::plugin::Trigger::Idle.name()
                    }),
                    tokens: stats
                        .map(|stats| (stats.tokens_before, stats.tokens_after)),
                }),
            _ => None,
        })
        .collect();
    let prompt = first_prompt(store, &record.id).await?;
    let mut view = RunView::from_timeline(
        RunId(record.id.clone().into()),
        record
            .title
            .clone()
            .unwrap_or_else(|| crate::titles::placeholder(&prompt)),
        &record.agent,
        &record.model,
        &timeline,
    )
    .started(started(&record.created_at));
    let start = stored_start(store, &record.id).await;
    if let Some(start) = &start {
        view.project = start.project.clone();
        view.repos = start.repos.clone();
        // Where one that works in several repositories landed so far.
        if start.repos.len() > 1 {
            let landed = stored_landings(store, &record.id).await?;
            view.landings = start
                .repos
                .iter()
                .enumerate()
                .map(|(at, repo)| crate::view::RepoLanding {
                    repo: repo.clone(),
                    landed: landed
                        .iter()
                        .find(|(known, _)| match known {
                            Some(known) => *known == *repo.0,
                            None => at == 0,
                        })
                        .map(|(_, changes)| *changes),
                    ..Default::default()
                })
                .collect();
        }
    }
    view.issue = super::issues::stored_issue(store, &record.id).await;
    let plugin_cost = store
        .plugin_costs(&record.id)
        .await?
        .iter()
        .map(|cost| cost.cost_usd)
        .sum();
    let stop = match record.status {
        Status::Done => Some(StopReason::Stop),
        Status::Cancelled => Some(StopReason::Cancelled),
        Status::Failed => Some(StopReason::Error(
            record.error.clone().unwrap_or_else(|| "failed".into()),
        )),
        Status::Limit => Some(StopReason::Error("stopped at a limit".into())),
        // heiko closed while it ran; a run still `running` in the store
        // is one this heiko does not run, so it was cut off too.
        Status::Interrupted | Status::Running => None,
    };
    match stop {
        Some(stop) => view.finish_stored(stop, record.cost_usd, plugin_cost),
        None => view.interrupted_stored(record.cost_usd, plugin_cost),
    }
    // The plan it started with, as it showed live.
    if let Some(start) = start {
        view.set_base_plan(
            &record.model,
            start.effort.as_deref().unwrap_or("auto"),
            start.access.as_deref().unwrap_or_default(),
            start.workspace.as_deref(),
        );
    }
    if let RunKind::Fork { parent, fork_seq } = &record.kind {
        let turn = store
            .plugin_entries(parent, WORKSPACE_PLUGIN)
            .await?
            .iter()
            .filter(|(seq, _)| seq <= fork_seq)
            .filter_map(|(_, body)| super::landing::home_link(body))
            .map(|link| link.turn)
            .next_back()
            .unwrap_or(0);
        view = view.with_origin(Origin::Fork {
            from: RunId(parent.clone().into()),
            turn,
        });
    }
    Ok(view)
}

/// How `run` ended for good, if it did (see [`endings`]).
pub(super) async fn stored_ending(
    store: &Store,
    run: &str,
    listed: Option<&HashSet<String>>,
) -> anyhow::Result<Option<Ending>> {
    if !store.plugin_entries(run, DROPPED_RECORD).await?.is_empty() {
        return Ok(Some(Ending::Dropped));
    }
    if let Some(shipped) = store
        .plugin_entries(run, super::pull_request::SHIPPED_RECORD)
        .await?
        .into_iter()
        .rev()
        .find_map(|(_, body)| {
            serde_json::from_str::<super::pull_request::ShippedRecord>(&body)
                .ok()
        })
        && shipped.merged
    {
        return Ok(Some(Ending::Merged {
            prs: shipped.prs.len().max(shipped.local_bookmarks.len()),
        }));
    }
    let Some(record) = store.run(run).await? else {
        return Ok(None);
    };
    let entered = entered_of(store, run).await?;
    let (landings, links) = match record.kind {
        RunKind::Fork { parent, .. } | RunKind::Subagent { parent, .. } => {
            let of_parent =
                |entries: Vec<(i64, String)>| -> Vec<(String, String)> {
                    entries
                        .into_iter()
                        .map(|(_, body)| (parent.clone(), body))
                        .collect()
                };
            let landings = if entered.is_empty() {
                of_parent(store.plugin_entries(&parent, LANDING_RECORD).await?)
            } else {
                store.plugin_entries_everywhere(LANDING_RECORD).await?
            };
            let links = of_parent(
                store.plugin_entries(&parent, WORKSPACE_PLUGIN).await?,
            );
            (landings, links)
        }
        RunKind::Root => {
            let landings =
                store.plugin_entries_everywhere(LANDING_RECORD).await?;
            let links =
                store.plugin_entries_everywhere(WORKSPACE_PLUGIN).await?;
            (landings, links)
        }
    };
    let entered = HashMap::from([(run.to_owned(), entered)]);
    Ok(landed(&landings, &links, &entered, listed).remove(run))
}

/// The extra repositories `run` works in beside its first, by id, that
/// it changed: every repository of its project is mounted (ADR 0076),
/// and one it never touched has nothing to land.
async fn entered_of(store: &Store, run: &str) -> anyhow::Result<Vec<String>> {
    let touched = touched_by(store, run).await?;
    Ok(stored_start(store, run)
        .await
        .map(|start| {
            start
                .repos
                .into_iter()
                .skip(1)
                .map(|id| id.0.to_string())
                .filter(|id| touched.contains(id))
                .collect()
        })
        .unwrap_or_default())
}

/// The repositories `run` changed beside its first, by id
/// ([`touched`]).
pub(super) async fn touched_by(
    store: &Store,
    run: &str,
) -> anyhow::Result<HashSet<String>> {
    let links: Vec<(String, String)> = store
        .plugin_entries(run, WORKSPACE_PLUGIN)
        .await?
        .into_iter()
        .map(|(_, body)| (run.to_owned(), body))
        .collect();
    Ok(touched(&links).remove(run).unwrap_or_default())
}

/// The repositories each run changed beside its first, by id, from its
/// own `(run, body)` links: a turn that changed files there, or a
/// commit there.
fn touched(links: &[(String, String)]) -> HashMap<String, HashSet<String>> {
    let mut touched: HashMap<String, HashSet<String>> = HashMap::new();
    for (run, body) in links {
        if let Some(link) = Link::parse(body)
            && link.changed
            && link.from.is_none()
            && let Some(repo) = link.repo
        {
            touched.entry(run.clone()).or_default().insert(repo);
        }
    }
    touched
}

/// Where `run` landed for good so far: for each landing, the
/// repository by id (none for its home) and how many changes it
/// brought.
pub(super) async fn stored_landings(
    store: &Store,
    run: &str,
) -> anyhow::Result<Vec<(Option<String>, usize)>> {
    Ok(store
        .plugin_entries_everywhere(LANDING_RECORD)
        .await?
        .iter()
        .filter_map(|(_, body)| {
            serde_json::from_str::<LandingRecord>(body).ok()
        })
        .filter(|record| record.from == run && !record.kept)
        .map(|record| (record.repo, record.landing.changes.len()))
        .collect())
}

/// How each run that ended for good ended: the chats that landed or
/// were dropped, by id. A chat landed when its parent recorded a landing
/// from it (`Host::land`), or a change it brought (a sub-agent landing
/// as it returns); it was dropped when it keeps a [`DROPPED_RECORD`].
pub(super) async fn endings(
    store: &Store,
    listed: Option<&HashSet<String>>,
) -> anyhow::Result<HashMap<String, Ending>> {
    let landings = store.plugin_entries_everywhere(LANDING_RECORD).await?;
    let links = store.plugin_entries_everywhere(WORKSPACE_PLUGIN).await?;
    // Of the repositories each run has mounted, the ones it changed.
    let touched = touched(&links);
    let mut entered_by: HashMap<String, Vec<String>> = HashMap::new();
    for (run, body) in store.plugin_entries_everywhere(HOST_RECORD).await? {
        if let Ok(record) =
            serde_json::from_str::<heiko_ui_plugin::HostRecord>(&body)
        {
            for id in record.repos.into_iter().skip(1) {
                if !touched
                    .get(&run)
                    .is_some_and(|repos| repos.contains(id.0.as_str()))
                {
                    continue;
                }
                let entry = entered_by.entry(run.clone()).or_default();
                let id = id.0.to_string();
                if !entry.contains(&id) {
                    entry.push(id);
                }
            }
        }
    }
    let mut endings = landed(&landings, &links, &entered_by, listed);
    for (run, body) in store
        .plugin_entries_everywhere(super::pull_request::SHIPPED_RECORD)
        .await?
    {
        if let Ok(shipped) =
            serde_json::from_str::<super::pull_request::ShippedRecord>(&body)
            && shipped.merged
        {
            endings.insert(
                run,
                Ending::Merged {
                    prs: shipped.prs.len().max(shipped.local_bookmarks.len()),
                },
            );
        }
    }
    for (run, _) in store.plugin_entries_everywhere(DROPPED_RECORD).await? {
        endings.insert(run, Ending::Dropped);
    }
    Ok(endings)
}

/// The chats that landed, from their parents' `(parent, body)` landing
/// records and links. A chat that was allowed into other repositories
/// (`entered`, their ids by chat) landed once it did in each of them
/// that is still `listed` (ADR 0075): until then it is open, with more
/// to land.
fn landed(
    landings: &[(String, String)],
    links: &[(String, String)],
    entered: &HashMap<String, Vec<String>>,
    listed: Option<&HashSet<String>>,
) -> HashMap<String, Ending> {
    let mut landed: HashMap<String, Ending> = HashMap::new();
    for (parent, body) in links {
        let Some(from) = Link::parse(body).and_then(|link| link.from) else {
            continue;
        };
        let on = RunId(parent.as_str().into());
        match landed
            .entry(from)
            .or_insert(Ending::Landed { on, changes: 0 })
        {
            Ending::Landed { changes, .. } => *changes += 1,
            Ending::Merged { .. } | Ending::Dropped => {}
        }
    }
    // A landing's record counts its changes itself, and covers one that
    // brought none. One the chat went on from did not end it (ADR 0034).
    let mut elsewhere: HashMap<String, HashSet<String>> = HashMap::new();
    for (parent, body) in landings {
        let Ok(record) = serde_json::from_str::<LandingRecord>(body) else {
            continue;
        };
        if record.kept {
            continue;
        }
        match record.repo {
            Some(repo) => {
                elsewhere.entry(record.from).or_default().insert(repo);
            }
            None => {
                landed.insert(
                    record.from,
                    Ending::Landed {
                        on: RunId(parent.as_str().into()),
                        changes: record.landing.changes.len(),
                    },
                );
            }
        }
    }
    landed.retain(|run, _| {
        entered.get(run).is_none_or(|repos| {
            repos
                .iter()
                .filter(|repo| {
                    listed.is_none_or(|listed| listed.contains(repo.as_str()))
                })
                .all(|repo| {
                    elsewhere.get(run).is_some_and(|done| done.contains(repo))
                })
        })
    });
    landed
}

/// The words a run was started with: its own first message, not one a
/// fork inherited.
pub(super) async fn first_prompt(
    store: &Store,
    run: &str,
) -> anyhow::Result<String> {
    let body = store.first_prompt(run).await?;
    let words = body
        .and_then(|body| serde_json::from_str::<Message>(&body).ok())
        .and_then(|message| match message {
            Message::User(user) => Some(crate::view::user_words(&user.content)),
            _ => None,
        });
    Ok(words.unwrap_or_default())
}

/// Past runs, rebuilt from their stored transcripts, each under the
/// repository it recorded: the latest, and the runs `pinned` however old
/// they are.
pub async fn history(
    store: &Store,
    pinned: &[String],
) -> anyhow::Result<Vec<RunView>> {
    history_with(store, pinned, None).await
}

async fn history_with(
    store: &Store,
    pinned: &[String],
    listed: Option<&HashSet<String>>,
) -> anyhow::Result<Vec<RunView>> {
    let endings = endings(store, listed).await?;
    let mut records = store.recent_runs(HISTORY).await?;
    for id in pinned {
        if !records.iter().any(|record| &record.id == id)
            && let Some(record) = store.run(id).await?
        {
            records.push(record);
        }
    }
    let mut views = Vec::with_capacity(records.len());
    for record in &records {
        views.push(stored_view(store, record).await?);
    }
    // Sub-agents are left out of the list: they come back under the
    // runs that called them, however they ended, newest first.
    let parents: Vec<RunId> =
        views.iter().map(|view| view.id.clone()).collect();
    for parent in parents {
        for record in store.subagents(&parent.0).await?.into_iter().rev() {
            let view = stored_view(store, &record).await?.with_origin(
                Origin::SubAgent {
                    parent: parent.clone(),
                },
            );
            if let Some(parent) =
                views.iter_mut().find(|view| view.id == parent)
            {
                let child = ChildRun::of(&view, ChildKind::SubAgent, None);
                parent.children.push(child);
            }
            views.push(view);
        }
    }
    // Each fork is listed under the run it came from, too. A finished
    // fork that has not landed waits in its parent's chat; a dropped one
    // is closed, and the chat leaves it out.
    let forks: Vec<(RunId, ChildRun)> = views
        .iter()
        .filter_map(|view| match &view.origin {
            Origin::Fork { from, .. } => {
                Some((from.clone(), ChildRun::of(view, ChildKind::Fork, None)))
            }
            _ => None,
        })
        .collect();
    for view in &mut views {
        view.ending = endings.get(&*view.id.0).cloned();
    }
    for (parent, fork) in forks {
        if let Some(view) = views.iter_mut().find(|view| view.id == parent) {
            if !fork.status.is_live() {
                view.fork_finished(&fork.id);
            }
            view.children.push(fork);
        }
    }
    Ok(views)
}

pub(super) fn started(created_at: &str) -> String {
    created_at.get(..16).map_or_else(
        || created_at.to_owned(),
        |minute| minute.replace('T', " "),
    )
}

impl Host {
    /// Fills a rebuilt run's context window from live providers when the
    /// static OpenAI table did not know the run's model.
    fn fill_context_window(&self, view: &mut RunView, models: &Models) {
        if view.context.window.is_none()
            && let Some(option) = models.find(&view.model)
        {
            view.context.window = Some(option.context);
        }
    }

    /// Runs from earlier sessions, newest first, rebuilt from the store.
    /// The view of `repo`'s main chat, as history shows it.
    pub async fn main_view(
        &self,
        repo: &Repo,
    ) -> anyhow::Result<Option<RunView>> {
        let Some(main) = &repo.main else {
            return Ok(None);
        };
        match self.store.run(&main.0).await? {
            Some(record) => {
                let mut view = stored_view(&self.store, &record).await?;
                self.fill_context_window(&mut view, &self.models());
                Ok(Some(view))
            }
            None => Ok(None),
        }
    }

    pub async fn history(&self) -> anyhow::Result<Vec<RunView>> {
        let listed = self.listed_repo_ids();
        let mut views =
            history_with(&self.store, &self.mains(), Some(&listed)).await?;
        self.fill_homes(&mut views);
        // A top-level run heiko closed under before it stored its first
        // message is nobody's: the host answered that it did not start,
        // and with no parent (ADR 0076) nothing says where it would work.
        views.retain(|view| {
            !(view.origin == Origin::Root
                && view.repos.is_empty()
                && view.project.as_str().is_empty()
                && !view
                    .items
                    .iter()
                    .any(|item| matches!(item, crate::view::Item::User(_))))
        });
        let models = self.models();
        for view in &mut views {
            self.fill_context_window(view, &models);
            // What their calls left going ended with the heiko before.
            view.outlived_its_work();
        }
        Ok(views)
    }

    /// Gives a home to each run heiko closed under before it recorded
    /// where it works: a main chat is at home in the repository whose
    /// main chat it is, and a chat or a sub-agent where the run it came
    /// from is, as [`Self::slot_of_run`] has them work. Without it the
    /// interface would list such a run under whichever project comes
    /// first.
    fn fill_homes(&self, views: &mut [RunView]) {
        for view in views.iter_mut().filter(|view| view.repos.is_empty()) {
            let main = self
                .list
                .lock()
                .expect("not poisoned")
                .repos
                .iter()
                .find(|listed| listed.main.as_deref() == Some(&*view.id.0))
                .map(|listed| listed.name.clone());
            if let Some(name) = main {
                let record = self.record_for(&name);
                view.project = record.project;
                view.repos = record.repos;
            }
        }
        // A sub-agent of a chat that had none either: once more.
        for _ in 0..2 {
            let homes: std::collections::HashMap<RunId, _> = views
                .iter()
                .filter(|view| !view.repos.is_empty())
                .map(|view| {
                    (
                        view.id.clone(),
                        (view.project.clone(), view.repos.clone()),
                    )
                })
                .collect();
            for view in views.iter_mut().filter(|view| view.repos.is_empty()) {
                let from = match &view.origin {
                    Origin::Fork { from, .. } => from,
                    Origin::SubAgent { parent } => parent,
                    Origin::Root => continue,
                };
                if let Some((project, repos)) = homes.get(from) {
                    view.project = project.clone();
                    view.repos = repos.clone();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository counts as one a run worked in, for its landing,
    /// once a turn of its own changed files there: the others of its
    /// project are mounted (ADR 0076) and have nothing to land.
    #[test]
    fn only_changed_repositories_are_touched() {
        let link = |repo: Option<&str>, changed: bool, from: Option<&str>| {
            serde_json::to_string(&Link {
                turn: 1,
                workspace: "w".into(),
                commit_id: "c".into(),
                change_id: "x".into(),
                changed,
                from: from.map(str::to_owned),
                snapshot: true,
                repo: repo.map(str::to_owned),
            })
            .unwrap()
        };
        let links = vec![
            ("run-1".to_owned(), link(None, true, None)),
            ("run-1".to_owned(), link(Some("b"), false, None)),
            ("run-2".to_owned(), link(Some("b"), true, None)),
            ("run-3".to_owned(), link(Some("b"), true, Some("run-4"))),
        ];
        let touched = touched(&links);
        assert!(
            !touched.contains_key("run-1"),
            "b untouched, home not counted"
        );
        assert!(touched["run-2"].contains("b"));
        assert!(!touched.contains_key("run-3"), "a landing is not its turn");
    }

    #[test]
    fn landed_ignores_entered_repositories_that_are_no_longer_listed() {
        let record = LandingRecord {
            from: "run-1".into(),
            title: "t".into(),
            landing: heiko_vcs::Landing {
                changes: Vec::new(),
                conflicts: Vec::new(),
                head: "h".into(),
            },
            recovered: false,
            kept: false,
            repo: None,
        };
        let landings = vec![(
            "main-1".to_owned(),
            serde_json::to_string(&record).unwrap(),
        )];
        let entered = HashMap::from([(
            "run-1".to_owned(),
            vec!["removed-repo".to_owned()],
        )]);
        // Without a listed set, the unlanded entered repo keeps the run open.
        assert!(landed(&landings, &[], &entered, None).is_empty());
        // Once the entered repo is no longer listed, landing the home repo
        // ends the run instead of leaving it stuck forever.
        let listed = HashSet::from(["home-repo".to_owned()]);
        assert!(matches!(
            landed(&landings, &[], &entered, Some(&listed)).get("run-1"),
            Some(Ending::Landed { .. })
        ));
    }
}
