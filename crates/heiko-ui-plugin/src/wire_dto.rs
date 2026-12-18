//! Shared pure wire DTOs and formatters for built-in plugins (`heiko-agents`,
//! `heiko-direnv`, `heiko-mcp`).
//!
//! Keeps `heiko-ui-rune` decoupled from plugin crates (ADR 0069) while giving
//! plugins and UI adapters a single source of truth for wire schemas and
//! pure summary/path formatters.

/// Wire DTOs for `heiko-agents` catalog `plugin_data` and `Settings`.
pub mod agents {
    use serde::{Deserialize, Serialize};

    pub const PLUGIN: &str = "heiko-agents";
    pub const DEFAULT_DAILY_CAP: u64 = 1_000_000;
    pub const DEFAULT_WINDOW_SECS: u64 = 30;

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

    /// Wire shape of `heiko-agents::Settings`.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        Serialize,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    #[serde(default)]
    pub struct StoredSettings {
        #[n(0)]
        pub model: Option<String>,
        #[n(1)]
        pub effort: Option<String>,
        #[n(2)]
        pub daily_cap: u64,
        #[n(3)]
        pub window_secs: u64,
        #[n(4)]
        pub extra_today: u64,
        #[n(5)]
        pub extra_day: Option<String>,
    }

    impl Default for StoredSettings {
        fn default() -> Self {
            Self {
                model: None,
                effort: None,
                daily_cap: DEFAULT_DAILY_CAP,
                window_secs: DEFAULT_WINDOW_SECS,
                extra_today: 0,
                extra_day: None,
            }
        }
    }
}

/// Wire DTOs for `heiko-direnv` project data, settings, and live run records.
pub mod direnv {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Serialize};

    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum DirenvRecord {
        #[n(0)]
        Asked {
            #[n(0)]
            repo: String,
            #[n(1)]
            envrc: String,
        },
        #[n(1)]
        Loading {
            #[n(0)]
            since: u64,
        },
        #[n(2)]
        Loaded,
        #[n(3)]
        Failed {
            #[n(0)]
            status: String,
            #[n(1)]
            output: String,
        },
        #[n(4)]
        Denied,
        #[n(5)]
        Off,
        #[n(6)]
        #[serde(other)]
        Other,
    }

    #[derive(
        Debug, Default, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    pub struct DirenvRunState {
        #[n(0)]
        #[serde(default)]
        pub now: Option<DirenvRecord>,
    }

    #[derive(
        Debug, Default, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    pub struct DirenvProjectData {
        #[n(0)]
        #[serde(default)]
        pub envrc: Vec<String>,
        #[n(1)]
        #[serde(default)]
        pub direnv: bool,
        #[n(2)]
        #[serde(default)]
        pub digests: BTreeMap<String, String>,
        #[n(3)]
        #[serde(default)]
        pub labels: BTreeMap<String, String>,
    }

    #[derive(
        Debug,
        Clone,
        Default,
        PartialEq,
        Eq,
        Serialize,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    pub struct DirenvStoredSettings {
        #[n(0)]
        #[serde(default)]
        pub repos: BTreeMap<String, bool>,
    }
}

/// Shared `heiko-mcp` JSON wire DTOs and tool-name parser.
pub mod mcp {
    use heiko_ui_client::contract::valid_server_name;
    use serde::Deserialize;
    use serde_json::Value;

    #[derive(
        Debug, Default, Clone, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    #[serde(default)]
    pub struct McpAuthInfo {
        #[n(0)]
        pub signed_in: bool,
    }

    #[derive(
        Debug, Default, Clone, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    #[serde(default)]
    pub struct McpServerRow {
        #[n(0)]
        pub name: String,
        #[n(1)]
        pub defined: Option<String>,
        #[n(2)]
        pub enabled: bool,
        #[n(3)]
        pub state: Option<String>,
        #[n(4)]
        pub off: Option<String>,
        #[cbor(n(5), with = "heiko_cbor_json::option")]
        pub entry: Option<Value>,
        #[n(6)]
        pub auth: Option<McpAuthInfo>,
    }

    pub fn parse_mcp_tool_name(tool: &str) -> Option<(&str, &str)> {
        let rest = tool.strip_prefix("mcp__")?;
        let (server, tool_name) = rest.split_once("__")?;
        if !valid_server_name(server) || tool_name.is_empty() {
            return None;
        }
        Some((server, tool_name))
    }
}
