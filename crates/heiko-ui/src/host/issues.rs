//! An issue is work that changes code (ADR 0075).
//!
//! The host knows an issue as an id on the run. As a run starts, it asks
//! the plugins for the rest ([`heiko_ui_plugin::HostHalf::run_started`]):
//! the one that keeps the project's issues adds the run to the issue it
//! was started on, or its parent's, and answers its id; a run started on
//! none has none. While a run has none, the host asks again as each of
//! its steps ends ([`Asker`]): once its agent opened its issue, the
//! answer is that issue. The run records the id itself
//! ([`heiko_ui_plugin::IssueRecord`], by [`repos::TagOnce`]), so it
//! names the same issue after a restart, and what it knows of its own
//! entries stays whole; it reports it too, so every interface's view of
//! the run has it at once. A fork works on its parent's issue, whatever
//! a plugin answers. A repository's main chat is a conversation, not
//! work: it has no issue, and its sub-agents have none from it.

use heiko_ui_plugin::{RunLanded, RunStarted};

use super::*;

/// What a run that starts works on.
pub(super) enum On {
    /// The issue with this id, or none.
    Issue(Option<String>),
    /// The issue the run it is a fork of works on.
    ForkOf(RunId),
}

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
    pub(super) fn asker(&self, repo: &RepoSlot) -> Asker {
        Asker {
            hosted: self.hosted.clone(),
            project: self.project_ctx_of(repo),
            cx: self.host_cx(),
            repo: repo.name.clone(),
        }
    }

    /// Tells the plugins that `run` started in `repo` on `text`, and
    /// answers the issue it works on: its parent's when it is a fork of
    /// a run that has one, else the one the first plugin answers, else
    /// the one it was started on. None when no plugin keeps issues and
    /// it was started on none. The run records it ([`Naming::say`]).
    pub(super) async fn name_issue(
        &self,
        run: &RunId,
        repo: &RepoSlot,
        on: On,
        text: &str,
    ) -> Option<String> {
        let (given, parent) = match on {
            On::Issue(issue) => (issue, None),
            On::ForkOf(parent) => (self.issue_of(&parent).await, Some(parent)),
        };
        let forked = parent.is_some() && given.is_some();
        let started = RunStarted {
            run: run.clone(),
            issue: given.clone(),
            parent,
            text: text.to_owned(),
            repo: repo.name.clone(),
        };
        let project = self.project_ctx_of(repo);
        let answered = crate::hosted::run_started(
            &self.hosted,
            &project,
            &started,
            &self.host_cx(),
        )
        .await;
        // A fork works on its parent's issue, whatever a plugin says.
        let issue = match (forked, answered) {
            (false, Some(answered)) => Some(answered),
            _ => given,
        }?;
        self.session(run, |session| session.issue = Some(issue.clone()));
        // What the plugin keeps of the project changed.
        self.catalog_changed();
        Some(issue)
    }

    /// Keeps that `run` landed in the repository named `repo`, for
    /// [`Host::tell_landed`]. A sub-agent's landing is its caller's
    /// work: the plugins do not hear it.
    pub(super) async fn note_landed(&self, run: &RunId, repo: &str) {
        let sub_agent = matches!(
            self.store.run(&run.0).await,
            Ok(Some(record)) if matches!(record.kind, RunKind::Subagent { .. })
        );
        if sub_agent {
            return;
        }
        let mut landed = self.landed.lock().expect("not poisoned");
        match landed.iter_mut().find(|(known, _)| known == run) {
            Some((_, repos)) => {
                if !repos.iter().any(|known| known == repo) {
                    repos.push(repo.to_owned());
                }
            }
            None => landed.push((run.clone(), vec![repo.to_owned()])),
        }
    }

    /// Tells the plugins of each run that landed since it last did
    /// ([`heiko_ui_plugin::HostHalf::run_landed`]), once per run with
    /// every repository it landed in.
    pub(super) async fn tell_landed(&self) {
        let landed =
            std::mem::take(&mut *self.landed.lock().expect("not poisoned"));
        if landed.is_empty() {
            return;
        }
        for (run, repos) in landed {
            let Ok(home) = self.slot_of_run(&run).await else {
                continue;
            };
            let project = self.project_ctx_of(&home);
            let landed = RunLanded {
                run,
                repos,
                prs: Vec::new(),
                stage: None,
            };
            crate::hosted::run_landed(
                &self.hosted,
                &project,
                &landed,
                &self.host_cx(),
            )
            .await;
        }
        // What the plugins keep of the project changed.
        self.catalog_changed();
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
