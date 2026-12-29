//! Record the local issue a session starts on or chooses while working.
//! Hosts forward changes in pull request status to the tracking plugin.

use heiko_ui_plugin::agents::{
    AgentId,
    AgentsControl,
    work::{
        PublishedChange,
        Repository as AgentRepository,
        StartChange,
        Tracker,
        Update,
    },
};

use super::*;

/// Only the tracker may attach a new issue. An explicit assignment
/// is already part of the host record when the first input is stored.
#[derive(Clone)]
pub(super) enum Tracking {
    Notify {
        recorded: Arc<tokio::sync::OnceCell<()>>,
        tracker: Arc<dyn Tracker>,
        owner: OwnerId,
        issue: IssueId,
    },
    Open(heiko_ui_plugin::IssueLink),
    Linked,
}

impl Tracking {
    /// Session admission and the first model turn can observe the durable
    /// write in either order. They share one idempotent tracker update.
    pub(super) async fn notify(&self, run: &RunId) -> anyhow::Result<()> {
        if let Self::Notify {
            recorded,
            tracker,
            owner,
            issue,
        } = self
        {
            recorded
                .get_or_try_init(|| async {
                    tracker
                        .record(
                            owner,
                            Update::Assigned {
                                run: run.clone(),
                                issue: issue.clone(),
                            },
                        )
                        .await
                        .map(|_| ())
                })
                .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl PluginRun for Tracking {
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        match self {
            Self::Notify { .. }
                if matches!(event, RunEvent::TurnStart { .. }) =>
            {
                if let Err(error) = self.notify(&ctx.run).await {
                    eprintln!(
                        "{}'s tracker could not record its assignment: {error}",
                        ctx.run.0
                    );
                    return;
                }
            }
            Self::Open(link)
                if matches!(
                    event,
                    RunEvent::ToolEnd { .. }
                        | RunEvent::TurnEnd { .. }
                        | RunEvent::RunEnd { .. }
                ) =>
            {
                let Some(issue) = link.assignment() else {
                    return;
                };
                // A failed projection stays pending until the next boundary.
                let record =
                    serde_json::json!(heiko_ui_plugin::HostEntry::Assigned {
                        issue: issue.to_owned()
                    });
                if let Err(error) = ctx.record(&record).await {
                    eprintln!(
                        "{}'s issue was not recorded: {error}",
                        ctx.run.0
                    );
                    return;
                }
                ctx.report(record);
            }
            _ => return,
        }
        *self = Self::Linked;
    }
}

/// Proof of an owner-local assignment, held until both the first input
/// and its tracker projection are visible to later starts.
pub(super) struct OpeningIssue {
    pub(super) id: IssueId,
    head: heiko_ui_plugin::points::IssueHead,
    _guard: tokio::sync::OwnedMutexGuard<()>,
}

impl OpeningIssue {
    fn ready(&self) -> anyhow::Result<&str> {
        anyhow::ensure!(
            self.head.can_start_change(),
            "Choose a ready, unblocked issue with no work session"
        );
        Ok(&self.head.title)
    }
}

impl Host {
    pub(super) fn tracking(
        &self,
        run: &mut heiko_ui_plugin::RunCtx,
        issue: Option<&IssueId>,
    ) -> Tracking {
        match issue {
            Some(issue) => match self.tracker() {
                Some(tracker) => Tracking::Notify {
                    recorded: Arc::default(),
                    tracker,
                    owner: run.owner.id(),
                    issue: issue.clone(),
                },
                None => Tracking::Linked,
            },
            None if run.owner.is_inbox() => Tracking::Linked,
            None => {
                let link = heiko_ui_plugin::IssueLink::default();
                run.services = std::mem::take(&mut run.services)
                    .offer(names::ISSUE_LINK, link.clone());
                Tracking::Open(link)
            }
        }
    }

    pub(super) fn tracker(&self) -> Option<Arc<dyn Tracker>> {
        self.provided(Services::default())
            .get::<Arc<dyn Tracker>>()
            .cloned()
    }

    pub(super) async fn open_issue(
        &self,
        owner: OwnerId,
        issue: IssueId,
    ) -> anyhow::Result<OpeningIssue> {
        let admission = self.run_table().admission(owner, &issue);
        let guard = admission.lock_owned().await;
        let head = self
            .tracker()
            .ok_or_else(|| anyhow::anyhow!("Local tracker is unavailable"))?
            .lookup(&owner, &issue)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "{} is not an issue of this tracker",
                    issue.as_str()
                )
            })?;
        Ok(OpeningIssue {
            id: issue,
            head,
            _guard: guard,
        })
    }

    /// A run under the same identity may be working in a checkout or be
    /// an independent direct chat. Only the registered Inbox can dispatch.
    async fn change_source(
        &self,
        agent: AgentId,
        run: &RunId,
    ) -> anyhow::Result<Arc<dyn AgentsControl>> {
        let control = self.agent_control()?;
        anyhow::ensure!(
            self.is_running(run)
                && control.inbox(agent).await?.as_ref() == Some(run)
                && HostRecord::load(&self.store, &run.0).await?.origin.inbox()
                    == Some(agent),
            "Start checkout work from this agent's Inbox"
        );
        Ok(control)
    }

    pub(super) async fn agent_repositories(
        &self,
        agent: AgentId,
        inbox: &RunId,
    ) -> anyhow::Result<Vec<AgentRepository>> {
        self.change_source(agent, inbox).await?;
        Ok(self
            .catalog_state()
            .list
            .entries()
            .iter()
            .filter(|repo| repo.allows(agent))
            .map(|repo| AgentRepository {
                id: repo.id.clone(),
                name: repo.name.clone(),
            })
            .collect())
    }

    /// An issue can be retried after a crash without creating a second
    /// checkout. A different repository needs a separate local issue.
    pub(super) async fn issue_change(
        &self,
        actor: heiko_ui_plugin::agents::Actor,
        inbox: RunId,
        change: StartChange,
    ) -> anyhow::Result<conversations::Opened> {
        use conversations::Opened;
        let agent = actor.id;
        let control = self.change_source(agent, &inbox).await?;
        let StartChange { issue, repository } = change;
        let owner = agent.scope();
        let request = issue_request(agent, &issue);
        let assignment = self.open_issue(owner, issue).await?;
        if let Some(row) = self.store.launched(request).await? {
            let record = HostRecord::for_run(&self.store, &row).await?;
            anyhow::ensure!(
                record.origin.owner == owner
                    && record.issue.as_ref() == Some(&assignment.id)
                    && record.origin.checkout.as_ref() == Some(&repository),
                "This issue already has a change. Use a separate issue for another repository."
            );
            let run = RunId(row.id.into());
            if !assignment.head.runs.contains(&run) {
                self.tracker()
                    .ok_or_else(|| {
                        anyhow::anyhow!("Local tracker is unavailable")
                    })?
                    .record(
                        &owner,
                        Update::Assigned {
                            run: run.clone(),
                            issue: assignment.id,
                        },
                    )
                    .await?;
                self.catalog_changed();
            }
            return Ok(Opened::Existing(run));
        }
        let title = assignment.ready()?.to_owned();
        let model = self.conversation_choice(owner, None)?;
        let (repo, grant) = self
            .catalog_state()
            .list
            .manageable(&repository)
            .and_then(|repo| {
                repo.checkout_grant(agent)
                    .map(|grant| (repo.clone(), grant))
            })
            .ok_or_else(|| {
                anyhow::anyhow!("Choose a repository granted in Agent settings")
            })?;
        let target = entering::Target::agent(
            self.identity(agent)?,
            Some(repo),
            actor.via,
        );
        let issue = assignment.id.clone();
        let opening = target.reserve(Some(assignment));
        let watch = heiko_ui_plugin::agents::work::Checkout {
            via: actor.via,
            run: opening.session.id().clone(),
            issue,
            repository: repository.clone(),
        };
        control.admit_change(agent, watch).await?;
        anyhow::ensure!(
            self.is_running(&inbox)
                && self
                    .catalog_state()
                    .list
                    .repo_by_id(&repository)
                    .and_then(|repo| repo.checkout_grant(agent))
                    == Some(grant),
            "Inbox or repository access changed before work could start"
        );
        let mut prompt = Prompt::heiko(
            "Work on the local issue assigned to this checkout. Call issue_show with no id to read the request and acceptance criteria. Make and verify the change here, commit with the VCS tools, then report the result on the issue. Leave publication for review.",
        );
        prompt.request = Some(request);
        let view = self.start_session(prompt, &model, opening).await?;
        Ok(Opened::Started(Box::new(view), title))
    }

    /// A change never inherits its repository's issue tracker.
    pub async fn issue_head_of(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Option<heiko_ui_plugin::points::IssueHead>> {
        let record = HostRecord::load(&self.store, &run.0).await?;
        let Some(issue) = record.issue else {
            return Ok(None);
        };
        self.tracker()
            .ok_or_else(|| anyhow::anyhow!("Local tracker is unavailable"))?
            .lookup(&record.origin.owner, &issue)
            .await
    }

    /// Only the session owner can record this change in a local issue.
    pub(super) async fn record_publication(
        &self,
        run: &RunId,
        change: PublishedChange,
    ) {
        let record = match HostRecord::load(&self.store, &run.0).await {
            Ok(record) => record,
            Err(error) => {
                eprintln!(
                    "Cannot load the tracker assignment for {run}: {error:#}"
                );
                return;
            }
        };
        if record.issue.is_none() {
            return;
        }
        let Some(tracker) = self.tracker() else {
            return;
        };
        let update = Update::Published {
            run: run.clone(),
            change,
        };
        match tracker.record(&record.origin.owner, update).await {
            Ok(true) => self.catalog_changed(),
            Ok(false) => {}
            Err(error) => {
                eprintln!("Could not record publication for {run}: {error}")
            }
        }
    }
}

/// One receipt per owner and local issue, independent of display names
/// and of the session that requested the work. UUIDv8 separates these
/// structured keys from the UI's random request IDs.
pub(super) fn issue_request(
    agent: AgentId,
    issue: &IssueId,
) -> heiko_store::RequestId {
    let label = format!("heiko/agent-change/{agent}/{}", issue.as_str());
    let hash = heiko_crdt::canonical::blake3_hash(label.as_bytes());
    uuid::Builder::from_custom_bytes(
        hash[..16].try_into().expect("fixed size hash"),
    )
    .into_uuid()
    .into()
}
