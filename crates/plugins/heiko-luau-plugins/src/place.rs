//! Public hook metadata contains no filesystem grants.

use heiko_ui_plugin::{ProjectCtx, RepoCtx};
use serde_json::{Value, json};

use crate::ProjectName;

impl From<&ProjectCtx> for ProjectName {
    fn from(project: &ProjectCtx) -> Self {
        Self {
            id: project.id.to_string(),
            name: project.name.clone(),
        }
    }
}

impl ProjectName {
    pub(crate) fn unlisted(id: heiko_ui_plugin::OwnerId) -> Self {
        Self {
            id: id.into(),
            name: id.into(),
        }
    }

    pub(crate) fn value(&self) -> Value {
        json!(self)
    }
}

/// The checkout ID names the repository. Its path cannot stand in for
/// the session's private workspace.
pub(crate) fn checkout_info(repo: &RepoCtx) -> Value {
    json!({"id":repo.id, "name":repo.name})
}

pub fn run_info(
    project: &str,
    checkout: Option<&RepoCtx>,
    agent: Option<&str>,
    model: &str,
) -> Value {
    let mut run = json!({"kind":"chat","project":project,"model":model});
    if let Some(repo) = checkout {
        run["checkout"] = checkout_info(repo);
    }
    if let Some(name) = agent {
        run["agent"] = json!(name);
    }
    run
}

/// Authority is separate from the metadata exposed to a Luau hook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) owner: Option<heiko_ui_plugin::OwnerId>,
    pub(crate) actor: Option<heiko_ui_plugin::agents::Actor>,
}
