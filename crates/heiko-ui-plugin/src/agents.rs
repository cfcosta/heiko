//! Commands available to a plugin with `uses.agents` in a named agent's turn.
//! The caller comes from the host. A peer can be sent a message or offered work.

pub mod work;

use heiko_clock::ScheduleCadence;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentName, registry::HostFuture};

/// A peer message has already taken one through eight hops. The host
/// advances the count. Zero, overflow and malformed saved events fail at
/// the storage boundary.
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
#[serde(try_from = "u8")]
pub struct Hop(u8);

impl Hop {
    pub const LIMIT: u8 = 8;
    pub const FIRST: Self = Self(1);
}

impl TryFrom<u8> for Hop {
    type Error = &'static str;

    fn try_from(n: u8) -> Result<Self, Self::Error> {
        match n {
            1..=Self::LIMIT => Ok(Self(n)),
            _ => Err("invalid peer message depth"),
        }
    }
}

/// Authority for commands issued during one turn. Never decoded from Luau.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Actor {
    pub id: AgentId,
    pub via: Option<Hop>,
}

impl Actor {
    pub fn direct(id: AgentId) -> Self {
        Self { id, via: None }
    }

    pub fn forward(self) -> Result<Hop, String> {
        let Some(previous) = self.via else {
            return Ok(Hop::FIRST);
        };
        Hop::try_from(previous.0 + 1).map_err(|_| format!(
            "Chain limit of {} messages reached. Finish the work or notify the person.",
            Hop::LIMIT
        ))
    }
}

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

/// Stable across name, purpose and capability changes. A name alone
/// cannot be decoded as the owner of a stored session.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Ord,
    PartialOrd,
    Serialize,
    Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct AgentId(uuid::Uuid);

impl AgentId {
    pub fn scope(self) -> crate::OwnerId {
        crate::OwnerId::Agent(self)
    }

    pub fn allocate() -> Self {
        Self(uuid::Uuid::now_v7())
    }
}

impl std::fmt::Display for AgentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl From<AgentId> for String {
    fn from(id: AgentId) -> Self {
        id.to_string()
    }
}

impl TryFrom<String> for AgentId {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl std::str::FromStr for AgentId {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let id =
            uuid::Uuid::parse_str(value).map_err(|_| "invalid agent id")?;
        if id.get_version_num() != 7
            || id.get_variant() != uuid::Variant::RFC4122
            || id.to_string() != value
        {
            return Err("invalid agent id");
        }
        Ok(Self(id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Purpose(String);

impl TryFrom<String> for Purpose {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = value.trim();
        if value.is_empty() {
            return Err("Say what it is for");
        }
        Ok(Self(value.to_owned()))
    }
}

impl Purpose {
    pub fn as_str(&self) -> &str {
        &self.0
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

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn persisted_owners_are_canonical_and_opaque() {
        let id = AgentId::allocate();
        assert_eq!(AgentId::try_from(id.to_string()), Ok(id));
        assert_eq!(
            serde_json::from_value::<AgentId>(serde_json::json!(id)).unwrap(),
            id
        );
        for bad in [
            "",
            "triage",
            "../secret",
            "0199b283-f06a-722b-0c75-476700ee3488",
            "0199b283-f06a-422b-8c75-476700ee3488",
            "0199B283-F06A-722B-8C75-476700EE3488",
        ] {
            assert!(
                serde_json::from_value::<AgentId>(serde_json::json!(bad))
                    .is_err()
            );
        }
        assert!(Purpose::try_from("     ".to_owned()).is_err());
        assert_eq!(
            Purpose::try_from("  Check tests  ".to_owned())
                .unwrap()
                .as_str(),
            "Check tests"
        );
    }
}
