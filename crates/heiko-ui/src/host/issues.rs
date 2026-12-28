//! Record the local issue a session starts on or chooses while working.
//! Hosts forward changes in pull request status to the tracking plugin.

use heiko_ui_plugin::agents::work::{Stage, Tracker, Update};

use super::*;

/// Only the tracker may attach a new issue. An explicit assignment
/// is already part of the host record when the first input is stored.
#[derive(Clone)]
pub(super) enum Tracking {
    Notify {
        tracker: Arc<dyn Tracker>,
        owner: ProjectId,
        issue: IssueId,
    },
    Open(heiko_ui_plugin::IssueLink),
    Linked,
}

#[async_trait]
impl PluginRun for Tracking {
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        match self {
            Self::Notify {
                tracker,
                owner,
                issue,
            } if matches!(event, RunEvent::TurnStart { .. }) => {
                if let Err(error) = tracker
                    .record(
                        owner,
                        Update::Assigned {
                            run: ctx.run.clone(),
                            issue: issue.clone(),
                        },
                    )
                    .await
                {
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

impl Host {
    pub(super) fn tracking(
        &self,
        run: &mut heiko_ui_plugin::RunCtx,
        issue: Option<&IssueId>,
    ) -> Tracking {
        match issue {
            Some(issue) => match self.tracker() {
                Some(tracker) => Tracking::Notify {
                    tracker,
                    owner: run.project.id.clone(),
                    issue: issue.clone(),
                },
                None => Tracking::Linked,
            },
            None => {
                let link = heiko_ui_plugin::IssueLink::default();
                run.services = std::mem::take(&mut run.services)
                    .offer(names::ISSUE_LINK, link.clone());
                Tracking::Open(link)
            }
        }
    }

    fn tracker(&self) -> Option<Arc<dyn Tracker>> {
        self.provided(Services::default())
            .get::<Arc<dyn Tracker>>()
            .cloned()
    }

    pub(super) async fn ensure_issue_in(
        &self,
        owner: &ProjectId,
        issue: &IssueId,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.tracker()
                .ok_or_else(|| anyhow::anyhow!("Local tracker is unavailable"))?
                .lookup(owner, issue)
                .await?
                .is_some(),
            "{} is not an issue of this tracker",
            issue.as_str()
        );
        Ok(())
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
            .lookup(&record.origin.owner.scope(), &issue)
            .await
    }

    /// Only the session owner can record this change in a local issue.
    pub(super) async fn notify_pr_stage(
        &self,
        run: &RunId,
        repos: Vec<String>,
        prs: Vec<heiko_ui_plugin::points::IssuePr>,
        stage: Stage,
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
            repos,
            prs,
            stage,
        };
        if let Err(error) =
            tracker.record(&record.origin.owner.scope(), update).await
        {
            eprintln!("Could not record publication for {run}: {error}");
        }
        self.catalog_changed();
    }
}
