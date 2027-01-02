//! Local edits. Serialized events carry the operation and target only.

use crate::{
    agents::{self, AgentId, SecretName},
    decide,
    keys,
};

#[derive(Clone, PartialEq, Eq)]
pub struct KeyValue(String);

impl KeyValue {
    pub const MAX_BYTES: usize = 4096;

    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        let value = raw.trim();
        if value.is_empty()
            || value.len() > Self::MAX_BYTES
            || value.chars().any(char::is_control)
        {
            return Err("Enter 1 to 4096 bytes without control characters.");
        }
        Ok(Self(value.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for KeyValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// The name is public. Only the local editor supplies its value.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct PluginKey {
    #[n(0)]
    pub package: String,
    #[n(1)]
    pub name: SecretName,
}

impl PluginKey {
    pub fn field(&self) -> String {
        format!("secret/{}/{}", self.package, self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Agent(AgentId, SecretName),
    Plugin(PluginKey),
    Decide,
    /// Whichever provider: one is connected at a time.
    Provider,
}

impl Target {
    pub fn plugin(&self) -> &'static str {
        match self {
            Self::Agent(..) => agents::NAME,
            Self::Decide => decide::NAME,
            Self::Provider => keys::NAME,
            Self::Plugin(_) => crate::luau::catalog::MANAGER,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum Edit {
    Plugin {
        key: PluginKey,
        #[serde(skip)]
        value: KeyValue,
    },
    Agent {
        agent: AgentId,
        name: SecretName,
        edit: agents::KeyEdit,
    },
    Decide {
        edit: decide::KeyEdit,
    },
    Provider {
        connect: keys::Connect,
    },
}

impl Edit {
    pub fn target(&self) -> Target {
        match self {
            Self::Agent { agent, name, .. } => {
                Target::Agent(*agent, name.clone())
            }
            Self::Decide { .. } => Target::Decide,
            Self::Provider { .. } => Target::Provider,
            Self::Plugin { key, .. } => Target::Plugin(key.clone()),
        }
    }
}
