//! Record the local issue a session starts on or chooses while working.
//! Hosts forward changes in pull request status to the tracking plugin.

use heiko_ui_plugin::{RunLanded, RunStarted};

use super::*;

/// Only the tracker may attach a new issue. An explicit assignment
/// is already part of the host record when the first input is stored.
#[derive(Clone)]
pub(super) enum Tracking {
    Notify(Box<Assignment>),
    Open(heiko_ui_plugin::IssueLink),
    Linked,
}

#[derive(Clone)]
pub(super) struct Assignment {
    hosted: Vec<crate::hosted::Hosted>,
    project: heiko_ui_plugin::ProjectCtx,
    cx: heiko_ui_plugin::UnscopedHostCx,
    issue: IssueId,
}

#[async_trait]
impl PluginRun for Tracking {
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        match self {
            Self::Notify(assignment)
                if matches!(event, RunEvent::TurnStart { .. }) =>
            {
                let started = RunStarted {
                    run: ctx.run.clone(),
                    issue: assignment.issue.clone(),
                };
                for hosted in &assignment.hosted {
                    hosted
                        .plugin
                        .run_started(
                            &hosted.state,
                            &assignment.project,
                            &started,
                            &assignment.cx,
                        )
                        .await;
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

pub(super) async fn stored_issue(store: &Store, run: &str) -> Option<IssueId> {
    stored_start(store, run).await?.issue
}

impl Host {
    /// The id of the issue `run` works on, if it has one: as this
    /// session knows it, else as the run recorded it.
    pub async fn issue_of(&self, run: &RunId) -> Option<IssueId> {
        if let Some(issue) = self.session_of(run).issue {
            return Some(issue);
        }
        let issue = stored_issue(&self.store, &run.0).await?;
        let mut rt = self.run_table();
        if let Some(entry) = rt.get_mut(run) {
            entry.session.issue = Some(issue.clone());
        }
        Some(issue)
    }

    pub(super) fn tracking(
        &self,
        run: &mut heiko_ui_plugin::RunCtx,
        issue: Option<&IssueId>,
    ) -> Tracking {
        match issue {
            Some(issue) => Tracking::Notify(Box::new(Assignment {
                hosted: self.hosted.clone(),
                project: run.project.clone(),
                cx: self.host_cx(),
                issue: issue.to_owned(),
            })),
            None => {
                let link = heiko_ui_plugin::IssueLink::default();
                run.services = std::mem::take(&mut run.services)
                    .offer(names::ISSUE_LINK, link.clone());
                Tracking::Open(link)
            }
        }
    }

    async fn local_issue(
        &self,
        owner: &ProjectId,
        issue: &IssueId,
    ) -> anyhow::Result<Option<heiko_ui_plugin::points::IssueHead>> {
        let services = self.provided(Services::default());
        let tracker = services
            .get::<Arc<dyn heiko_ui_plugin::agents::work::Tracker>>()
            .ok_or_else(|| {
                anyhow::anyhow!("Local issue tracker is unavailable")
            })?;
        tracker.lookup(owner, issue).await
    }

    pub(super) async fn ensure_issue_in(
        &self,
        owner: &ProjectId,
        issue: &IssueId,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.local_issue(owner, issue).await?.is_some(),
            "{} is not an issue of this tracker",
            issue.as_str()
        );
        Ok(())
    }

    /// A change never inherits its repository's issue tracker.
    pub async fn issue_head_of(
        &self,
        run: &RunId,
    ) -> Option<heiko_ui_plugin::points::IssueHead> {
        let record = stored_start(&self.store, &run.0).await?;
        self.local_issue(&record.origin.owner.scope(), record.issue.as_ref()?)
            .await
            .ok()?
    }

    /// Notifies project plugins of a PR lifecycle stage (`"shipped"`,
    /// `"updated"`, `"merged"`) on `run` (ADR 0077).
    pub(super) async fn notify_pr_stage(
        &self,
        run: &RunId,
        repos: Vec<String>,
        prs: Vec<heiko_ui_plugin::points::IssuePr>,
        stage: &str,
    ) {
        let Some(record) = stored_start(&self.store, &run.0).await else {
            return;
        };
        let Some(project) = self.project_ctx(&record.origin.owner.scope())
        else {
            return;
        };
        let landed = RunLanded {
            run: run.clone(),
            repos,
            prs,
            stage: Some(stage.to_owned()),
        };
        crate::hosted::run_landed(
            &self.hosted,
            &project,
            &landed,
            &self.host_cx(),
        )
        .await;
        self.catalog_changed();
    }
}
