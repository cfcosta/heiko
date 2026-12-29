//! Public hook metadata contains no filesystem grants.

use heiko_agent::tool::RunId;
pub use heiko_ui_client::bridge::OwnerSummary;
use heiko_ui_plugin::{
    OwnerId,
    RepoCtx,
    RepoId,
    RunCtx,
    agents::{Actor, AgentSession, SessionOwner},
};
use serde::Serialize;

use crate::runtime::{Data, JobRef};

/// Only jobs may open arbitrary owners' stores. Only a workspace can
/// carry a session. Its ID selects both the visible owner and local data.
#[derive(Clone, Debug, Default)]
pub enum Site {
    #[default]
    App,
    Job(JobRef),
    Workspace {
        owner: OwnerSummary,
        session: Option<Session>,
        data: Data,
    },
}

impl Site {
    pub(crate) fn workspace(
        owner: OwnerSummary,
        session: Option<Session>,
    ) -> Self {
        Self::Workspace {
            owner,
            session,
            data: Data::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub id: RunId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkout: Option<Checkout>,
    #[serde(flatten)]
    pub activity: Activity,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Activity {
    Turn {
        inbox: bool,
        model: String,
        external: bool,
        turn: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        call: Option<String>,
    },
    Action {
        live: bool,
    },
}

/// Only public checkout metadata crosses the hook boundary.
#[derive(Debug, Clone, Serialize)]
pub struct Checkout {
    id: RepoId,
    name: String,
}

impl From<&RepoCtx> for Checkout {
    fn from(repo: &RepoCtx) -> Self {
        Self {
            id: repo.id.clone(),
            name: repo.name.clone(),
        }
    }
}

/// Only public hook metadata is projected to JSON. The store key and
/// authority always come directly from the session owner.
#[derive(Clone)]
pub(crate) struct Chat {
    pub(crate) owner: SessionOwner,
    pub(crate) model: String,
    checkout: Option<Checkout>,
    external: bool,
}

impl From<&RunCtx> for Chat {
    fn from(run: &RunCtx) -> Self {
        Self {
            owner: run.owner.clone(),
            model: run.model.clone(),
            checkout: run.checkout.as_ref().map(Checkout::from),
            external: run.is_external_agent(),
        }
    }
}

impl Chat {
    pub(crate) fn place(&self) -> Place {
        match &self.owner {
            SessionOwner::Personal => Place::Workspace(OwnerId::Personal),
            SessionOwner::Agent { session, .. } => Place::Agent(*session),
        }
    }

    pub(crate) fn site(
        &self,
        id: &RunId,
        turn: u32,
        call: Option<&str>,
    ) -> Site {
        Site::workspace(
            OwnerSummary {
                id: self.owner.id(),
                name: self.owner.label().to_owned(),
            },
            Some(Session {
                id: id.clone(),
                checkout: self.checkout.clone(),
                activity: Activity::Turn {
                    inbox: self.owner.is_inbox(),
                    model: self.model.clone(),
                    turn,
                    external: self.external,
                    call: call.map(str::to_owned),
                },
            }),
        )
    }
}

/// Opening a workspace page lets the person view that workspace.
/// It never lets a page send a message as its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    App,
    Workspace(OwnerId),
    Agent(AgentSession),
}

impl Place {
    pub(crate) fn owner(self) -> Option<OwnerId> {
        match self {
            Self::App => None,
            Self::Workspace(owner) => Some(owner),
            Self::Agent(session) => Some(session.actor().id.scope()),
        }
    }

    pub(crate) fn actor(&self) -> Option<&Actor> {
        match self {
            Self::Agent(
                AgentSession::Work(actor) | AgentSession::Inbox(actor),
            ) => Some(actor),
            Self::App | Self::Workspace(_) => None,
        }
    }
}
