//! The decision service exposes its availability, never the credential.

use serde::{Deserialize, Serialize};

pub const NAME: &str = "heiko-decide";

/// A missing or unreadable catalog entry cannot authorize a write.
/// A host-supplied decider runs independently of a saved user key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Data {
    #[default]
    Unreadable,
    Unconfigured,
    Configured {
        stats: Stats,
    },
    Provided {
        stats: Stats,
    },
}

impl Data {
    pub fn available(&self) -> bool {
        matches!(self, Self::Configured { .. } | Self::Provided { .. })
    }
}

/// What the decider did this session.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Stats {
    pub model: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub spent: f64,
    pub latency_p50_ms: u32,
    /// Requests that got no answer.
    pub failed: u32,
}

/// TypeSafe accepts a single bearer token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token(crate::credentials::KeyValue);

impl Token {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        crate::credentials::KeyValue::parse(raw).ok()
            .filter(|v| !v.expose().chars().any(char::is_whitespace))
            .map(Self)
            .ok_or("Enter a valid TypeSafe key without spaces or control characters.")
    }

    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KeyEdit {
    Add {
        #[serde(skip)]
        value: Token,
    },
    Remove,
}

pub trait KeyWriter: Send + Sync {
    fn edit(
        &self,
        edit: KeyEdit,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<()>>;
}
