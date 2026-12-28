//! Public hook metadata contains no filesystem grants.

use heiko_ui_plugin::{
    OwnerId,
    ProjectCtx,
    RepoCtx,
    RunCtx,
    agents::{Actor, SessionOwner},
};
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

/// Only public hook metadata is projected to JSON. The store key and
/// authority always come directly from the session owner.
pub(crate) struct Chat {
    pub(crate) owner: SessionOwner,
    pub(crate) model: String,
    checkout: Option<Value>,
    external: bool,
}

impl From<&RunCtx> for Chat {
    fn from(run: &RunCtx) -> Self {
        Self {
            owner: run.owner.clone(),
            model: run.model.clone(),
            checkout: run.checkout.as_ref().map(checkout_info),
            external: run.is_external_agent(),
        }
    }
}

impl Chat {
    pub(crate) fn place(&self) -> Place {
        match &self.owner {
            SessionOwner::Personal => Place::Workspace(OwnerId::Personal),
            SessionOwner::Agent { actor, .. } => Place::Agent(*actor),
        }
    }

    pub(crate) fn label(&self) -> Value {
        ProjectName::from(&self.owner.context()).value()
    }

    pub(crate) fn info(
        &self,
        id: &heiko_agent::tool::RunId,
        decide: bool,
    ) -> Value {
        let mut run = json!({"kind":"chat","project":self.owner.id(),"model":self.model,"id":id.0.as_ref(),"decide":decide});
        if let Some(repo) = &self.checkout {
            run["checkout"] = repo.clone();
        }
        if let SessionOwner::Agent { name, .. } = &self.owner {
            run["agent"] = json!(name.as_str());
        }
        if self.external {
            run["external"] = json!(true);
        }
        run
    }
}

/// Opening a workspace page lets the person view that workspace.
/// It never lets a page send a message as its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    App,
    Workspace(OwnerId),
    Agent(Actor),
}

impl Place {
    pub(crate) fn owner(self) -> Option<OwnerId> {
        match self {
            Self::App => None,
            Self::Workspace(owner) => Some(owner),
            Self::Agent(actor) => Some(actor.id.scope()),
        }
    }

    pub(crate) fn actor(&self) -> Option<&Actor> {
        match self {
            Self::Agent(actor) => Some(actor),
            Self::App | Self::Workspace(_) => None,
        }
    }
}
