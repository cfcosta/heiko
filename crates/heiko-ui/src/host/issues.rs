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

    /// Fails unless `project`'s issues (as its plugins keep them) have
    /// `issue`, so a run never starts bound to another project's issue
    /// or a deleted one (issue #103).
    pub(super) async fn ensure_issue_in(
        &self,
        project: &ProjectId,
        issue: &str,
    ) -> anyhow::Result<()> {
        let found = match self.project_ctx(project) {
            Some(ctx) => find_issue_in_project_data(
                &self.registered_project_data(&ctx).await,
                issue,
            )
            .is_some(),
            None => false,
        };
        anyhow::ensure!(
            found,
            "{issue} is not an issue of this project (it may have been \
             deleted or moved): the run was not started"
        );
        Ok(())
    }

    /// Reads the [`heiko_ui_plugin::points::IssueHead`] of `run` from its
    /// project's issue plugin (`heiko-issues`), if `run` works on an issue.
    pub async fn issue_head_of(
        &self,
        run: &RunId,
    ) -> Option<heiko_ui_plugin::points::IssueHead> {
        let id = self.issue_of(run).await?;
        let home = self.slot_of_run(run).await.ok()?;
        let project = self.project_ctx_of(&home);
        let data = crate::hosted::project_data(
            &self.hosted,
            &project,
            &self.host_cx(),
        )
        .await;
        find_issue_in_project_data(&data, id.as_str())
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
        let Ok(home) = self.slot_of_run(run).await else {
            return;
        };
        let project = self.project_ctx_of(&home);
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

fn find_issue_in_project_data(
    data: &std::collections::BTreeMap<String, heiko_ui_plugin::PluginValue>,
    issue_id: &str,
) -> Option<heiko_ui_plugin::points::IssueHead> {
    let normalize = |mut raw: serde_json::Value| -> serde_json::Value {
        if let Some(obj) = raw.as_object_mut() {
            for key in
                ["runs", "waits_on", "blocks", "tags", "prs", "github_issues"]
            {
                if obj.get(key).is_some_and(serde_json::Value::is_object) {
                    obj.insert(
                        key.to_owned(),
                        serde_json::Value::Array(vec![]),
                    );
                }
            }
        }
        raw
    };
    let search_book =
        |book: &serde_json::Value| -> Option<heiko_ui_plugin::points::IssueHead> {
            let list = book.get("issues")?.as_array()?;
            for item in list {
                if item.get("id").and_then(serde_json::Value::as_str)
                    == Some(issue_id)
                {
                    return serde_json::from_value(normalize(item.clone()))
                        .ok();
                }
            }
            None
        };
    for value in data.values() {
        let json = value.json();
        if let Some(book) = json.get("issues")
            && let Some(found) = search_book(book)
        {
            return Some(found);
        }
        if let Some(entries) = json.as_object() {
            for entry in entries.values() {
                if let Some(book) = entry.get("issues")
                    && let Some(found) = search_book(book)
                {
                    return Some(found);
                }
            }
        }
    }
    None
}
