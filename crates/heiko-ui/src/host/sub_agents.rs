//! Sub-agents on the host (ADR 0026, 0031): each repository keeps its
//! [`SubAgents`] between turns, as they run beside the runs that called
//! them. Each one that ends joins its caller's landing queue, and
//! heiko's turn after the drain reports it, for the caller to go on
//! from.

use heiko_sub_agents::{Ending, Intercom, Taken};
use heiko_ui_plugin::sub_agent_policy::{SUB_AGENT_POLICY, SubAgentConfig};
use heiko_ui_state::queue::{SubAgentEnd, Waiting};

use super::{landing::Reading, lanes::DrainReport, queue::Lane, *};

/// What the person wrote to a sub-agent that it never read, as its
/// caller got it ([`Host::forward_unread`]).
pub(super) struct Forwarded {
    /// The message the caller got, quoting what the person wrote.
    pub(super) text: String,
    /// Whether it went into the caller's turn; else a turn of the caller
    /// starts with it.
    pub(super) steered: bool,
}

impl Host {
    /// Active sub-agent concurrency limit, `spawn` wording, and report
    /// templates from `heiko.sub-agent-policy`.
    pub(super) fn sub_agent_policy(&self) -> SubAgentConfig {
        let filler = self
            .slots
            .lock()
            .expect("not poisoned")
            .get(&SUB_AGENT_POLICY);
        filler.map(|p| p.config()).unwrap_or_default()
    }

    /// The sub-agents of `repo`'s runs, made the first time.
    pub(super) fn sub_agents_of(&self, repo: &RepoId) -> SubAgents {
        let state = self.repo_state(repo);
        state
            .sub_agents
            .get_or_init(|| {
                let max_running =
                    self.sub_agent_policy().effective_max_running();
                SubAgents::with_max_running(
                    Some(self.events.clone()),
                    None,
                    max_running,
                )
            })
            .clone()
    }

    /// The sibling sub-agent intercom bus for `repo`'s runs.
    pub(super) fn intercom_of(&self, repo: &RepoId) -> Intercom {
        self.sub_agents_of(repo).intercom()
    }

    /// Every repository's sub-agents.
    pub(super) fn all_sub_agents(&self) -> Vec<SubAgents> {
        let states = self.repo_states.lock().expect("not poisoned");
        states
            .values()
            .filter_map(|state| state.sub_agents.get().cloned())
            .collect()
    }

    /// Whether `run` is a sub-agent this session.
    pub fn is_sub_agent(&self, run: &RunId) -> bool {
        self.all_sub_agents()
            .iter()
            .any(|agents| agents.taken(run).is_some())
    }

    /// Explicit short title passed to `spawn` for `run`, if any.
    pub(super) fn sub_agent_title(&self, run: &RunId) -> Option<String> {
        self.all_sub_agents()
            .iter()
            .find_map(|agents| agents.title(run))
    }

    /// The initial title for a newly started sub-agent: its explicit
    /// `spawn` title (`explicit = true`), or the placeholder derived
    /// from its `spawn` task (`explicit = false`). Sent on `RunStart`
    /// so a sub-agent whose parent `codemode` call already ended never
    /// stays `Untitled`.
    pub(super) fn sub_agent_initial_title(
        &self,
        run: &RunId,
    ) -> Option<(String, bool)> {
        if let Some(title) = self.sub_agent_title(run) {
            return Some((title, true));
        }
        let task = self
            .all_sub_agents()
            .iter()
            .find_map(|agents| agents.task(run))?;
        let title = crate::titles::placeholder(&task);
        (title != "Untitled").then_some((title, false))
    }

    /// Whether `run` is a sub-agent still running.
    pub(super) fn sub_agent_running(&self, run: &RunId) -> bool {
        self.all_sub_agents()
            .iter()
            .any(|agents| agents.is_running(run))
    }

    /// Waits for `run` if it is a sub-agent whose end went by while its
    /// work is checked. Returns whether it waited.
    pub(super) async fn settle_sub_agent(&self, run: &RunId) -> bool {
        let Some(agents) = self
            .all_sub_agents()
            .into_iter()
            .find(|agents| agents.is_ending(run))
        else {
            return false;
        };
        let _ = agents.ended(run).await;
        true
    }

    /// How to steer `run`, a sub-agent still running.
    pub(super) fn sub_agent_control(
        &self,
        run: &RunId,
    ) -> Option<heiko_agent::agent::RunControl> {
        self.all_sub_agents()
            .iter()
            .find_map(|agents| agents.control(run))
    }

    /// Stops `run`, a sub-agent still running: its changes are dropped,
    /// and nothing reports it. Returns whether it was one.
    pub(super) fn stop_sub_agent(&self, run: &RunId) -> bool {
        self.all_sub_agents().iter().any(|agents| agents.stop(run))
    }

    /// Whether its caller's queue took `child` already, to land it.
    pub(super) fn sub_agent_taken(&self, child: &RunId) -> bool {
        self.all_sub_agents()
            .iter()
            .any(|agents| agents.taken(child) == Some(true))
    }

    /// Takes `child` to land it from its caller's queue. `false` when it is
    /// still running, or was taken before.
    pub(super) fn take_sub_agent(&self, child: &RunId) -> bool {
        self.all_sub_agents().iter().all(|agents| {
            !matches!(agents.take(child), Taken::Before(_) | Taken::Running)
        })
    }

    /// `child`, a sub-agent, ended: once its work is checked, it joins
    /// its caller's queue (unless the person stopped it), and what may
    /// land now lands. `unread` is what the person wrote to it that it
    /// never read: it goes to the caller, whose work it is now, with the
    /// report.
    pub async fn sub_agent_ended(
        &self,
        child: &RunId,
        unread: Vec<String>,
    ) -> anyhow::Result<DrainReport> {
        let main = self.parent_of(child).await?;
        let repo = self.slot_of_run(&main).await?.id;
        let agents = self.sub_agents_of(&repo);
        if let Some(title) = agents.title(child) {
            let _ = self.store.set_title(&child.0, &title).await;
        }
        let ending = agents.ended(child).await;
        // Its work was kept or dropped, and its workspace closed: what it
        // left running there has nowhere to go on.
        if let Some(dir) = agents.closed(child) {
            self.workspace_closed(&main, &dir).await;
        }
        let state = self.repo_state(&repo);
        let _draining = state.draining.lock().await;
        let end = match ending {
            // Not this session's, or the person stopped it: nothing to
            // land or report.
            None | Some(Ending::Stopped) => None,
            Some(Ending::Done { limit, .. }) => Some(SubAgentEnd {
                limit: limit.map(|limit| limit.name().to_owned()),
                unread,
                ..SubAgentEnd::default()
            }),
            // Its work stays beside its caller's for this session: recorded
            // as dropped, so the next start sweeps it (`Host::sweep`).
            Some(Ending::Kept { limit, changes, .. }) => {
                let permit = state.lock_lifecycle().await;
                self.record_dropped(child, Some(&main), &permit).await?;
                drop(permit);
                Some(SubAgentEnd {
                    limit: limit.map(|limit| limit.name().to_owned()),
                    kept: Some(changes),
                    unread,
                    ..SubAgentEnd::default()
                })
            }
            Some(
                ending @ (Ending::Failed { .. } | Ending::Retained { .. }),
            ) => Some(SubAgentEnd {
                failed: Some(ending_text(&ending)),
                unread,
                ..SubAgentEnd::default()
            }),
        };
        if let Some(end) = end {
            let reports_only = end.failed.is_some() || end.kept.is_some();
            // Programmatic `tools.await_subagents` takes ownership of
            // `reports_only` sub-agents inside the caller's codemode turn:
            // skip queueing a duplicate follow-up report unless the person
            // sent unread messages that still need forwarding.
            let already_consumed = reports_only
                && end.unread.is_empty()
                && agents.taken(child) == Some(true);
            if !already_consumed {
                let title = self.title_of(child).await?;
                // What it brings, so its place in the queue shows it before
                // its turn to land previews it again. Read without writing:
                // main may be in a turn. One with nothing to land, or that
                // cannot be read, shows none.
                let (changes, conflicts) = match reports_only {
                    true => (0, Vec::new()),
                    false => self
                        .land_dry(child, Reading::Forecast)
                        .await
                        .map(|landing| {
                            (landing.changes.len(), landing.conflicts)
                        })
                        .unwrap_or_default(),
                };
                let actions = self
                    .with_lane(&main, |lane: &mut Lane| {
                        lane.queue(Waiting {
                            run: child.0.to_string(),
                            title,
                            changes,
                            conflicts,
                            confirmed: Vec::new(),
                            sub_agent: Some(end),
                        })
                    })
                    .await?;
                self.perform(&main, actions).await?;
            }
        }
        let (drained, landings) = self.drain_locked(&main).await?;
        self.report(&main, drained, landings).await
    }

    /// Hands `unread`, which the person wrote to `child` and it never
    /// read, to `main`, its caller: steered into the caller's turn when
    /// it is going, else for a turn of the caller to start with.
    pub(super) async fn forward_unread(
        &self,
        main: &RunId,
        child: &RunId,
        unread: &[String],
    ) -> anyhow::Result<Forwarded> {
        let title = self.title_of(child).await?;
        let text = self.sub_agent_policy().forwarded(&title, &child.0, unread);
        let steered = self.steer(main, &text).await? == Delivery::Steered;
        Ok(Forwarded { text, steered })
    }

    /// The message of heiko's turn after a drain: each sub-agent it
    /// reports, then the conflicts to resolve, if any.
    pub(super) async fn report_prompt(
        &self,
        reported: &[Waiting],
        landings: &[(RunId, Landing)],
        resolve: Option<String>,
    ) -> Option<String> {
        if reported.is_empty() {
            return resolve;
        }
        let policy = self.sub_agent_policy();
        let mut sections: Vec<String> = Vec::new();
        for waiting in reported {
            let run = RunId(waiting.run.as_str().into());
            let end = waiting.sub_agent.clone().unwrap_or_default();
            let unread = policy.unread_note(&end.unread);
            let record = self.store.run(&run.0).await.ok().flatten();
            let meter = record
                .as_ref()
                .map(heiko_ui_plugin::sub_agent_policy::format_run_meter)
                .unwrap_or_default();
            if let Some(failed) = &end.failed {
                sections.push(policy.format_failed(
                    &waiting.title,
                    &waiting.run,
                    failed,
                    &meter,
                    &unread,
                ));
                continue;
            }
            let answer =
                record.and_then(|record| record.result).unwrap_or_default();
            if let Some(kept) = &end.kept {
                let limit = end.limit.as_deref().and_then(limit_of);
                let note = self
                    .vcs()
                    .map(|vcs| vcs.kept_note(kept, limit))
                    .unwrap_or_default();
                sections.push(policy.format_finished(
                    &waiting.title,
                    &waiting.run,
                    &meter,
                    &answer,
                    &note,
                    &unread,
                ));
                continue;
            }
            let note = landings
                .iter()
                .find(|(landed, _)| *landed == run)
                .zip(self.vcs())
                .map(|((_, landing), vcs)| {
                    vcs.landing_note(
                        landing,
                        &landing.conflicts,
                        end.limit.as_deref().and_then(limit_of),
                    )
                })
                .unwrap_or_default();
            sections.push(policy.format_finished(
                &waiting.title,
                &waiting.run,
                &meter,
                &answer,
                &note,
                &unread,
            ));
        }
        sections.extend(resolve);
        sections.push(policy.report_end);
        Some(sections.join("\n\n"))
    }
}

/// A limit from its name in the queue's records.
fn limit_of(name: &str) -> Option<heiko_agent::event::LimitKind> {
    heiko_agent::event::LimitKind::ALL
        .into_iter()
        .find(|limit| limit.name() == name)
}

/// What an ending with nothing to land says, for the report.
fn ending_text(ending: &Ending) -> String {
    match ending {
        Ending::Failed { error } => {
            format!("it failed ({error}), and its changes were dropped")
        }
        Ending::Retained { error, workspace } => format!(
            "it could not finalize its work ({error}); its workspace was \
             kept at {}, with its commits, for recovery",
            workspace.display()
        ),
        Ending::Done { .. } | Ending::Kept { .. } => "it finished".to_owned(),
        Ending::Stopped => "the person stopped it".to_owned(),
    }
}
