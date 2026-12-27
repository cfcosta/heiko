//! Record the local issue a session starts on or chooses while working.
//! Hosts forward changes in pull request status to the tracking plugin.

use heiko_ui_plugin::{RunLanded, RunStarted};

use super::*;

/// How long a run that ended waits for the host to say its issue.
const NAMING: std::time::Duration = std::time::Duration::from_secs(15);

/// Says a run's issue to the run, once the host knows it: the run
/// records it ([`Named`]).
pub(super) struct Naming(tokio::sync::watch::Sender<Option<Option<String>>>);

/// A run's end of a [`Naming`]: its issue, once the host said it.
#[derive(Clone)]
pub(super) struct Named(tokio::sync::watch::Receiver<Option<Option<String>>>);

impl Naming {
    pub(super) fn new() -> (Self, Named) {
        let (naming, named) = tokio::sync::watch::channel(None);
        (Self(naming), Named(named))
    }

    /// The run works on `issue`, or on none.
    pub(super) fn say(self, issue: Option<String>) {
        self.0.send_replace(Some(issue));
    }
}

impl Named {
    /// What the host said so far: the issue, or that there is none.
    pub(super) fn now(&self) -> Option<Option<String>> {
        self.0.borrow().clone()
    }

    /// [`Self::now`], once the host said it; no issue when it never
    /// does.
    pub(super) async fn wait(&mut self) -> Option<Option<String>> {
        let said = self.0.wait_for(|said| said.is_some());
        match tokio::time::timeout(NAMING, said).await {
            Ok(Ok(said)) => said.clone(),
            _ => Some(None),
        }
    }
}

/// Asks the plugins which issue a run of one project works on by now
/// ([`heiko_ui_plugin::HostHalf::run_started`], naming none): the one
/// its agent opened, or none yet. A plugin that keeps issues answers
/// the same for the same run however often, and makes nothing.
#[derive(Clone)]
pub(super) struct Asker {
    hosted: Vec<crate::hosted::Hosted>,
    project: heiko_ui_plugin::ProjectCtx,
    cx: heiko_ui_plugin::UnscopedHostCx,
    repo: String,
}

impl Asker {
    /// The issue `run` works on by now, if a plugin says it has one.
    pub(super) async fn ask(&self, run: &RunId) -> Option<String> {
        let asked = RunStarted {
            run: run.clone(),
            issue: None,
            parent: None,
            text: String::new(),
            repo: self.repo.clone(),
        };
        crate::hosted::run_started(
            &self.hosted,
            &self.project,
            &asked,
            &self.cx,
        )
        .await
    }
}

/// How a run comes by its issue, for the run to record it
/// ([`repos::TagOnce`]): what the host says as it starts, when it is
/// starting, then, while it has none, what the plugins say as each of
/// its steps ends.
#[derive(Clone)]
pub(super) struct Finding {
    pub(super) named: Option<Named>,
    pub(super) asker: Asker,
}

/// The id of the issue the stored run `run` recorded, if it did.
pub(super) async fn stored_issue(store: &Store, run: &str) -> Option<String> {
    stored_start(store, run).await?.issue
}

impl Host {
    /// The id of the issue `run` works on, if it has one: as this
    /// session knows it, else as the run recorded it.
    pub async fn issue_of(&self, run: &RunId) -> Option<String> {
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

    /// What asks the plugins which issue a run of `repo`'s project works
    /// on by now.
    pub(super) fn asker(&self, session: &heiko_ui_plugin::RunCtx) -> Asker {
        Asker {
            hosted: self.hosted.clone(),
            project: session.project.clone(),
            cx: self.host_cx(),
            repo: session
                .checkout()
                .map(|repo| repo.name.clone())
                .unwrap_or_default(),
        }
    }

    /// A plugin may attach work during startup. Preserve any explicit
    /// issue if no plugin answers.
    pub(super) async fn name_issue(
        &self,
        run: &RunId,
        session: &heiko_ui_plugin::RunCtx,
        given: Option<String>,
        text: &str,
    ) -> Option<String> {
        let started = RunStarted {
            run: run.clone(),
            issue: given.clone(),
            parent: None,
            text: text.to_owned(),
            repo: session
                .checkout()
                .map(|repo| repo.name.clone())
                .unwrap_or_default(),
        };
        let project = session.project.clone();
        let answered = crate::hosted::run_started(
            &self.hosted,
            &project,
            &started,
            &self.host_cx(),
        )
        .await;
        let issue = answered.or(given)?;
        self.session(run, |session| session.issue = Some(issue.clone()));
        // What the plugin keeps of the project changed.
        self.catalog_changed();
        Some(issue)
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
        find_issue_in_project_data(&data, &id)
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
