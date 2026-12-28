//! Where a hook works (ADR 0075): the project it belongs to, and the
//! repositories it has there, as a Luau hook reads them in `env.run` and
//! `env.project`.

use heiko_ui_plugin::{ProjectCtx, RepoCtx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A repository as a hook reads it: `{ id, name, path }`, the path its
/// checkout's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoAt {
    pub id: String,
    pub name: String,
    pub path: String,
}

impl From<&RepoCtx> for RepoAt {
    fn from(repo: &RepoCtx) -> Self {
        Self {
            id: repo.id.0.to_string(),
            name: repo.name.clone(),
            path: repo.checkout.display().to_string(),
        }
    }
}

impl From<&RepoAt> for RepoAt {
    fn from(repo: &RepoAt) -> Self {
        repo.clone()
    }
}

/// A project as a hook reads it (`env.project`): `{ id, name, repos }`,
/// all its repositories in the project's order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProjectAt {
    pub id: String,
    pub name: String,
    pub repos: Vec<RepoAt>,
}

impl From<&ProjectCtx> for ProjectAt {
    fn from(project: &ProjectCtx) -> Self {
        Self {
            id: project.id.0.clone(),
            name: project.name.clone(),
            repos: project.repos.iter().map(RepoAt::from).collect(),
        }
    }
}

impl ProjectAt {
    /// The project with the id `id` as a hook reads it while the host
    /// lists none such: under its id, with no repositories. A plugin's
    /// store there is still its store.
    pub fn unlisted(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: id.to_owned(),
            repos: Vec::new(),
        }
    }

    /// `env.project`.
    pub fn value(&self) -> Value {
        json!(self)
    }

    /// `env.run` of a hook of the project outside any run:
    /// `{ project, repos }`, all its repositories.
    pub fn run(&self) -> Value {
        json!({ "project": self.id, "repos": self.repos })
    }
}

/// Public session information. The optional agent name is descriptive.
/// Authority travels separately with the host-provided agent ID.
pub fn run_info<R>(
    project: &str,
    repos: &[R],
    agent: Option<&str>,
    model: &str,
) -> Value
where
    for<'a> &'a R: Into<RepoAt>,
{
    json!({
        "kind": "chat",
        "project": project,
        "repos": repos.iter().map(Into::into).collect::<Vec<RepoAt>>(),
        "agent": agent,
        "model": model,
    })
}

/// The project `env.run` names when the host gave no more of it: under
/// its id, with the repositories the run works in. `None` for a run with
/// no project.
pub fn project_of_run(run: &Value) -> Option<ProjectAt> {
    let id = run["project"].as_str()?;
    let repos =
        serde_json::from_value(run["repos"].clone()).unwrap_or_default();
    Some(ProjectAt {
        id: id.to_owned(),
        name: id.to_owned(),
        repos,
    })
}

/// Authority is separate from the metadata exposed to a Luau hook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) owner: Option<heiko_ui_plugin::ProjectId>,
    pub(crate) actor: Option<heiko_ui_plugin::agents::Actor>,
}
