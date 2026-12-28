//! Commands available to a plugin with `uses.agents` in a named agent's turn.
//! The caller comes from the host. A peer can be sent a message or offered work.

pub mod work;

use heiko_clock::ScheduleCadence;
pub use heiko_identity::{Actor, AgentId, Hop, Purpose};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentName, registry::HostFuture};

/// The host resolves a roster entry before constructing a session. Every
/// built-in sees the same principal, even when its services are filtered.
/// Grants such as MCP connections are issued separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOwner {
    Personal,
    Agent {
        actor: Actor,
        name: AgentName,
        purpose: Purpose,
    },
}

impl SessionOwner {
    pub fn id(&self) -> crate::OwnerId {
        match self {
            Self::Personal => crate::OwnerId::Personal,
            Self::Agent { actor, .. } => actor.id.scope(),
        }
    }

    pub fn actor(&self) -> Option<Actor> {
        match self {
            Self::Personal => None,
            Self::Agent { actor, .. } => Some(*actor),
        }
    }

    pub fn context(&self) -> crate::ProjectCtx {
        match self {
            Self::Personal => crate::ProjectCtx::personal(),
            Self::Agent { actor, name, .. } => crate::ProjectCtx {
                id: actor.id.scope(),
                name: name.as_str().to_owned(),
            },
        }
    }
}

impl From<Identity> for SessionOwner {
    fn from(profile: Identity) -> Self {
        Self::Agent {
            actor: Actor::direct(profile.id),
            name: profile.name,
            purpose: profile.purpose,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Notify {
        text: String,
    },
    Ask {
        question: String,
        #[serde(default)]
        choices: Vec<String>,
    },
    Waiting {},
    Send {
        to: AgentName,
        text: String,
    },
    Handoff {
        to: AgentName,
        key: work::RequestKey,
        brief: work::Brief,
    },
    Receipt {
        key: work::RequestKey,
    },
    Schedule {
        plan: Value,
    },
    Scheduled {},
    Unschedule {
        name: String,
    },
}

/// Authority for one agent's MCP connections, issued by the host. It
/// cannot be decoded from a plugin request, a path or a saved session.
#[derive(Clone)]
pub struct ServerAccess {
    pub agent: AgentId,
    pub servers: std::collections::BTreeSet<String>,
    pub sandbox: Result<crate::RepoLauncher, String>,
}

pub trait AgentsControl: Send + Sync {
    fn server_access(&self, actor: AgentId) -> Option<ServerAccess>;

    fn call<'a>(
        &'a self,
        actor: Actor,
        command: Command,
    ) -> HostFuture<'a, Result<Value, String>>;
}

/// What a due timer does. A notification never creates a model turn.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TimerAction {
    #[default]
    Wake,
    Notify,
}

/// Persisted timer, also used by the local UI and the plugin bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheduled {
    pub name: String,
    pub note: String,
    pub when: When,
    pub action: TimerAction,
    /// Next occurrence as epoch seconds.
    pub next: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    Once,
    Repeat(ScheduleCadence),
}

impl When {
    /// How often, in a few words: `once`, `every 15m`, `09:00 Mon Fri`.
    pub fn label(&self) -> String {
        match self {
            When::Once => "once".to_owned(),
            When::Repeat(cadence) => cadence.label(),
        }
    }
}

/// Resolved from the installed roster each time a session opens.
/// A session persists just its owner's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: AgentId,
    pub name: AgentName,
    pub purpose: Purpose,
    pub servers: std::collections::BTreeSet<String>,
}

impl Identity {
    pub fn context(&self) -> crate::ProjectCtx {
        crate::ProjectCtx {
            id: self.id.scope(),
            name: self.name.as_str().to_owned(),
        }
    }
}

/// Read access for the session host. Plugins receive only their current
/// actor through the invocation's scoped services.
pub trait Directory: Send + Sync {
    fn lookup(&self, id: AgentId) -> Option<Identity>;
    fn named(&self, name: &AgentName) -> Option<Identity>;
    fn list(&self) -> Vec<Identity>;
}
