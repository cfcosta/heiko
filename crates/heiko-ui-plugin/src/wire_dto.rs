//! Shared pure wire DTOs for `heiko-agents`.
//!
//! Keeps `heiko-ui-rune` decoupled from plugin crates (ADR 0069) while giving
//! the remaining shell-side `heiko-agents` projections a typed schema.

/// Wire DTOs for `heiko-agents` catalog `plugin_data`.
pub mod agents {
    use serde::Deserialize;

    pub use crate::agents::{Scheduled as ScheduledData, When as WhenData};

    pub const PLUGIN: &str = "heiko-agents";

    /// Lightweight deserialization of `heiko-agents`'s catalog `plugin_data`.
    /// Intentionally omits any secret values so private key material is never
    /// retained or projected; only secret names and `set` flags are decoded.
    #[derive(Debug, Default, Deserialize)]
    pub struct OverviewData {
        #[serde(default)]
        pub agents: Vec<AgentData>,
    }

    impl OverviewData {
        pub fn owner(&self, scope: &str) -> Option<&AgentData> {
            self.agents
                .iter()
                .find(|agent| agent.id.scope().as_str() == scope)
        }
    }
    #[derive(Debug, Deserialize)]
    pub struct AgentData {
        pub id: crate::agents::AgentId,
        pub name: String,
        #[serde(default)]
        pub purpose: String,
        #[serde(default)]
        pub status: StatusData,
        #[serde(default)]
        pub versions: Vec<VersionData>,
        #[serde(default)]
        pub triggers: Vec<TriggerData>,
        #[serde(default)]
        pub scheduled: Vec<ScheduledData>,
        #[serde(default)]
        pub used_today: u64,
        #[serde(default)]
        pub cap_today: u64,
        #[serde(default)]
        pub queued: usize,
        #[serde(default)]
        pub model: String,
        #[serde(default)]
        pub effort: String,
        #[serde(default)]
        pub last: Option<LastData>,
        #[serde(default)]
        pub chat: Option<String>,
        #[serde(default)]
        pub sandbox: Option<String>,
        #[serde(default)]
        pub notices: Vec<NoticeData>,
        #[serde(default)]
        pub secrets: Vec<SecretData>,
    }

    #[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
    #[serde(tag = "state", rename_all = "snake_case")]
    pub enum StatusData {
        #[default]
        Waiting,
        Working,
        Paused,
        AtCap,
        Broken {
            #[serde(default)]
            error: String,
        },
    }

    #[derive(Debug, Deserialize)]
    pub struct SecretData {
        pub name: String,
        #[serde(default)]
        pub set: bool,
    }

    #[derive(Debug, Deserialize)]
    pub struct TestResultData {
        #[serde(default)]
        pub passed: bool,
    }

    #[derive(Debug, Deserialize)]
    pub struct VersionData {
        #[serde(default)]
        pub commit: String,
        #[serde(default)]
        pub summary: String,
        #[serde(default)]
        pub tests: Vec<TestResultData>,
        #[serde(default)]
        pub live: bool,
        #[serde(default)]
        pub error: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    pub struct TriggerData {
        #[serde(default)]
        pub name: String,
        pub kind: TriggerKindData,
        #[serde(default)]
        pub last: Option<i64>,
        #[serde(default)]
        pub next: Option<i64>,
        #[serde(default)]
        pub error: Option<String>,
        #[serde(default)]
        pub live: Option<bool>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum TriggerKindData {
        Schedule(heiko_clock::ScheduleCadence),
        Command {
            command: String,
            #[serde(default)]
            hint: Option<String>,
        },
        Poll {
            source: String,
            every: String,
        },
        Stream {
            url: String,
        },
        Mcp {
            server: String,
            uri: String,
        },
        Message,
    }

    #[derive(Debug, Deserialize)]
    pub struct LastData {
        pub at: i64,
        pub line: String,
    }

    #[derive(Debug, Deserialize)]
    pub struct NoticeData {
        #[serde(default)]
        pub id: String,
        #[serde(default)]
        pub at: i64,
        #[serde(default)]
        pub text: String,
        #[serde(default)]
        pub choices: Option<Vec<String>>,
    }
}
