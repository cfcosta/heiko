//! Commands available to a plugin with `uses.agents` in a named agent's turn.
//! The caller comes from the host. An agent can address a peer only via `Send`.

use heiko_clock::ScheduleCadence;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentName, registry::HostFuture};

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
    HopsOf {
        input: String,
    },
    Send {
        to: AgentName,
        text: String,
        hops: u64,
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
        actor: AgentId,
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
    /// The plugin store key is disjoint from local checkout ids.
    pub fn scope(self) -> crate::ProjectId {
        crate::ProjectId(format!("agent-{self}"))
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
        let id =
            uuid::Uuid::parse_str(&value).map_err(|_| "invalid agent id")?;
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
            repos: Vec::new(),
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
