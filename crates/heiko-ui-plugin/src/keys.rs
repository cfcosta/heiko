//! Model providers reached with an API key, and model servers the person
//! runs (ADR 0098). What the plugin `heiko-keys` shows and can be asked;
//! a key itself never crosses this contract except in [`Connect`], which
//! only the window of the computer can send.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::credentials::KeyValue;

pub const NAME: &str = "heiko-keys";

/// The action of the plugin that carries an [`Act`].
pub const ACT: &str = "act";

/// What the person filled in to connect. Serialized, it holds no key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Connect {
    pub to: To,
    #[serde(skip)]
    pub key: Option<KeyValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum To {
    /// A provider of the catalog, with what its address needs.
    Provider {
        id: String,
        fields: BTreeMap<String, String>,
    },
    /// Any server that answers as OpenAI's API does.
    Server { name: String, address: String },
}

/// Saves a key after trying it.
pub trait KeyWriter: Send + Sync {
    fn connect(
        &self,
        connect: Connect,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<()>>;
}

/// What the plugin knows across repositories.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// In the order they were connected.
    pub connected: Vec<Connected>,
    /// What is on this computer and not in use yet, once looked for.
    pub found: Vec<Found>,
    /// The last thing tried, until it works or is dismissed.
    pub attempt: Option<Attempt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connected {
    /// The prefix of its models.
    pub id: String,
    pub name: String,
    pub models: u32,
    /// The address of a server the person gave; none for a provider.
    pub address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub place: Place,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "place", rename_all = "snake_case", deny_unknown_fields)]
pub enum Place {
    /// A key in this variable of heiko's environment.
    Variable { variable: String },
    /// A server running on this computer.
    Running { models: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    /// None: another address, which has no id before it works.
    pub id: Option<String>,
    pub name: String,
    /// None while it is being tried.
    pub error: Option<String>,
}

/// What any client may ask for: nothing here carries a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    /// Looks for keys and servers on this computer.
    Look,
    /// Uses what was found, by its id.
    Use {
        id: String,
    },
    Remove {
        id: String,
    },
    /// Forgets why the last attempt failed.
    Dismiss,
}
