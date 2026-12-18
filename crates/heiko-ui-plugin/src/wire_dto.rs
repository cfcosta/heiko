//! Shared pure wire DTOs for `heiko-agents`.
//!
//! Keeps `heiko-ui-rune` decoupled from plugin crates (ADR 0069) while giving
//! the remaining shell-side `heiko-agents` projections a typed schema.

/// Wire DTOs for `heiko-agents` catalog `plugin_data`.
pub mod agents {
    use serde::Deserialize;

    pub const PLUGIN: &str = "heiko-agents";

    /// Lightweight deserialization of `heiko-agents`'s catalog `plugin_data`.
    /// Intentionally omits any secret values so private key material is never
    /// retained or projected; only secret names and `set` flags are decoded.
    #[derive(
        Debug, Default, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    pub struct OverviewData {
        #[n(0)]
        #[serde(default)]
        pub agents: Vec<AgentData>,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct AgentData {
        #[n(0)]
        pub name: String,
        #[n(1)]
        #[serde(default)]
        pub purpose: String,
        #[n(2)]
        #[serde(default)]
        pub status: StatusData,
        #[n(3)]
        #[serde(default)]
        pub versions: Vec<VersionData>,
        #[n(4)]
        #[serde(default)]
        pub triggers: Vec<TriggerData>,
        #[n(5)]
        #[serde(default)]
        pub scheduled: Vec<ScheduledData>,
        #[n(6)]
        #[serde(default)]
        pub used_today: u64,
        #[n(7)]
        #[serde(default)]
        pub cap_today: u64,
        #[n(8)]
        #[serde(default)]
        pub queued: usize,
        #[n(9)]
        #[serde(default)]
        pub model: String,
        #[n(10)]
        #[serde(default)]
        pub effort: String,
        #[n(11)]
        #[serde(default)]
        pub last: Option<LastData>,
        #[n(12)]
        #[serde(default)]
        pub chat: Option<String>,
        #[n(13)]
        #[serde(default)]
        pub sandbox: Option<String>,
        #[n(14)]
        #[serde(default)]
        pub notices: Vec<NoticeData>,
        #[n(15)]
        #[serde(default)]
        pub secrets: Vec<SecretData>,
    }

    #[derive(
        Debug,
        Default,
        Clone,
        PartialEq,
        Eq,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    #[serde(tag = "state", rename_all = "snake_case")]
    pub enum StatusData {
        #[default]
        #[n(0)]
        Waiting,
        #[n(1)]
        Working,
        #[n(2)]
        Paused,
        #[n(3)]
        AtCap,
        #[n(4)]
        Broken {
            #[n(0)]
            #[serde(default)]
            error: String,
        },
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct SecretData {
        #[n(0)]
        pub name: String,
        #[n(1)]
        #[serde(default)]
        pub set: bool,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct TestResultData {
        #[n(0)]
        #[serde(default)]
        pub passed: bool,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct VersionData {
        #[n(0)]
        #[serde(default)]
        pub commit: String,
        #[n(1)]
        #[serde(default)]
        pub summary: String,
        #[n(2)]
        #[serde(default)]
        pub tests: Vec<TestResultData>,
        #[n(3)]
        #[serde(default)]
        pub live: bool,
        #[n(4)]
        #[serde(default)]
        pub error: Option<String>,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct TriggerData {
        #[n(0)]
        #[serde(default)]
        pub name: String,
        #[n(1)]
        pub kind: TriggerKindData,
        #[n(2)]
        #[serde(default)]
        pub last: Option<i64>,
        #[n(3)]
        #[serde(default)]
        pub next: Option<i64>,
        #[n(4)]
        #[serde(default)]
        pub error: Option<String>,
        #[n(5)]
        #[serde(default)]
        pub live: Option<bool>,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum TriggerKindData {
        #[n(0)]
        Schedule {
            #[n(0)]
            #[serde(default)]
            every: Option<String>,
            #[n(1)]
            #[serde(default)]
            at: Option<String>,
            #[n(2)]
            #[serde(default)]
            days: Vec<String>,
        },
        #[n(1)]
        Command {
            #[n(0)]
            command: String,
            #[n(1)]
            #[serde(default)]
            hint: Option<String>,
        },
        #[n(2)]
        Poll {
            #[n(0)]
            source: String,
            #[n(1)]
            every: String,
        },
        #[n(3)]
        Stream {
            #[n(0)]
            url: String,
        },
        #[n(4)]
        Mcp {
            #[n(0)]
            server: String,
            #[n(1)]
            uri: String,
        },
        #[n(5)]
        Message,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct ScheduledData {
        #[n(0)]
        #[serde(default)]
        pub name: String,
        #[n(1)]
        #[serde(default)]
        pub note: String,
        #[n(2)]
        #[serde(default)]
        pub when: Option<WhenData>,
        #[n(3)]
        #[serde(default)]
        pub next: i64,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum WhenData {
        #[n(0)]
        Once {
            #[n(0)]
            #[serde(default)]
            at: i64,
        },
        #[n(1)]
        Every {
            #[n(0)]
            every: String,
        },
        #[n(2)]
        Daily {
            #[n(0)]
            at: String,
            #[n(1)]
            #[serde(default)]
            days: Vec<String>,
        },
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct LastData {
        #[n(0)]
        pub at: i64,
        #[n(1)]
        pub line: String,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct NoticeData {
        #[n(0)]
        #[serde(default)]
        pub id: String,
        #[n(1)]
        #[serde(default)]
        pub at: i64,
        #[n(2)]
        #[serde(default)]
        pub text: String,
        #[n(3)]
        #[serde(default)]
        pub choices: Option<Vec<String>>,
    }
}
