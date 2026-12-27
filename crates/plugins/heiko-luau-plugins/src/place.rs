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

    /// Whether `name` is one of its repositories.
    pub fn has(&self, name: &str) -> bool {
        self.repos.iter().any(|repo| repo.name == name)
    }
}

/// `env.run`'s part a run's host gives: its kind, its project's id, the
/// repositories it works in (its home first), the kind of heiko's own
/// repository it is in, and its model.
pub fn run_info<R>(
    kind: &str,
    project: &str,
    repos: &[R],
    repo_kind: Option<&str>,
    model: &str,
) -> Value
where
    for<'a> &'a R: Into<RepoAt>,
{
    json!({
        "kind": kind,
        "project": project,
        "repos": repos.iter().map(Into::into).collect::<Vec<RepoAt>>(),
        "repo_kind": repo_kind,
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

/// The location of a hook and the host identity allowed to act there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub project: Option<ProjectAt>,
    /// The hook's repository, by name.
    pub home: Option<String>,
    /// Only the host can supply this. A checkout name grants no identity.
    pub actor: Option<heiko_ui_plugin::AgentName>,
}

impl Place {
    /// A hook of `project` outside any run: its first repository is its
    /// home.
    pub fn of_project(project: ProjectAt) -> Self {
        Self {
            home: project.repos.first().map(|repo| repo.name.clone()),
            project: Some(project),
            actor: None,
        }
    }

    /// A run's, from its `env.run` and what the host gave of its
    /// project: its home is the first repository it works in.
    pub fn of_run(run: &Value, project: Option<ProjectAt>) -> Self {
        Self {
            home: run["repos"][0]["name"].as_str().map(str::to_owned),
            project: project.or_else(|| project_of_run(run)),
            actor: run
                .get("agent")
                .and_then(|a| serde_json::from_value(a.clone()).ok()),
        }
    }

    /// The id of the hook's project.
    pub fn id(&self) -> Option<&str> {
        self.project.as_ref().map(|project| project.id.as_str())
    }
}
