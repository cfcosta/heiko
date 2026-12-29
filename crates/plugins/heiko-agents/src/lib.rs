//! Agents have a stable identity, an inbox and optional Luau code.
//! Sessions are opened on demand. The host keeps the roster, packages
//! and timer state independently of any checkout or chat.
//!
//! - [`Overview`], [`Agent`], [`Trigger`], [`Version`]: the agents as
//!   the host last read them, for every interface.
//! - [`Settings`] holds a model choice, delivery window and token budget.
//! - [`Act`]: what the interface asks the host.
//! - [`event`]: the message an agent's events reach it as.

#[cfg(feature = "host")]
mod agents;
pub mod alert;
#[cfg(feature = "host")]
pub mod artifacts;
pub use heiko_ai::responses::request::ReasoningEffort;
pub use heiko_clock::{Interval, ScheduleCadence, Weekday};
pub use heiko_ui_plugin::{
    AgentName,
    agents::{
        Agent,
        AgentId,
        Allowance,
        DailyGrant,
        Last,
        MAX_TEXT,
        NAME,
        Notice,
        NoticeId,
        NoticeKind,
        Overview,
        Poll,
        PollSource,
        Purpose,
        Resource,
        ScheduleId,
        Scheduled,
        SecretName,
        Settings,
        Status,
        Stream,
        StreamVia,
        TimerAction,
        Trigger,
        TriggerKind,
        Version,
        VersionState,
        When,
        apps,
        default_model,
        default_model_in,
    },
};
#[cfg(feature = "host")]
pub mod env;
pub mod event;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
pub mod poll;
#[cfg(feature = "host")]
pub mod registry;
#[cfg(feature = "host")]
pub mod resource;
#[cfg(feature = "host")]
pub mod roster;
#[cfg(feature = "host")]
pub mod sandbox;
pub mod shown;
#[cfg(feature = "host")]
pub mod state;
#[cfg(feature = "host")]
pub mod stream;
pub mod ui;

#[cfg(feature = "host")]
pub use agents::{
    Agents,
    SAVE_SOON,
    scheduled::{MAX_SCHEDULED, Made, Plan},
    talk::MAX_MESSAGE,
};
#[cfg(feature = "host")]
pub use half::AgentsHost;
/// The host's clock and local days (heiko-clock), which chats' and Luau
/// plugins' local times go by too.
#[cfg(feature = "host")]
pub use heiko_clock as clock;
use heiko_ui_plugin::agents::authored::{Entry, Program};
/// One case of an agent's tests, as a Luau plugin's come out.
pub use heiko_ui_plugin::luau::TestResult;
use serde::{Deserialize, Serialize};
pub use ui::AgentsUi;

/// The entry point of a named agent's installed program.
#[cfg(feature = "host")]
pub const AGENT: heiko_ui_plugin::luau::Root = Program::ROOT;

/// What an agent named `name` with `source` as its entry holds, by paths:
/// what a new one is, or a test's.
#[cfg(feature = "host")]
pub fn package(name: &str, source: &str) -> Vec<(String, String)> {
    vec![
        (
            heiko_ui_plugin::luau::MANIFEST.to_owned(),
            heiko_ui_plugin::luau::Manifest::text(
                name,
                &format!("The agent {name}."),
            ),
        ),
        (AGENT.entry.to_owned(), source.to_owned()),
    ]
}

/// The skill heiko ships for an agent writing itself.
pub const SKILL: &str = NAME;

/// The composer command that makes a new agent: `/agent <purpose>`.
pub const COMMAND: &str = "agent";

/// The file at an agent's root that declares what wakes it.
pub const ENTRY: &str = Program::ROOT.entry;

/// Whether `name` can name an agent, and so its repository: lower-case
/// letters, digits and dashes, starting with a letter, at most 40.
pub fn valid_name(name: &str) -> bool {
    heiko_ui_plugin::AgentName::try_from(name.to_owned()).is_ok()
}

/// A single edit, applied to the latest registration. A client cannot
/// overwrite another field or grant tokens by replaying old settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "field",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Setting {
    Model(String),
    Effort(ReasoningEffort),
    DailyCap(u64),
    WindowSecs(u64),
}
impl Setting {
    fn apply(self, settings: &mut Settings) {
        match self {
            Self::Model(model) => settings.model = Some(model),
            Self::Effort(effort) => settings.effort = effort,
            Self::DailyCap(tokens) => settings.daily_cap = tokens,
            Self::WindowSecs(seconds) => settings.window_secs = seconds,
        }
    }
}

/// The person's message from a workspace. Only the host selects a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ChatMessage(String);

impl TryFrom<String> for ChatMessage {
    type Error = &'static str;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::try_from(raw.as_str())
    }
}

impl TryFrom<&str> for ChatMessage {
    type Error = &'static str;
    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        let text = raw.trim();
        if text.is_empty() {
            return Err("Write a message first");
        }
        if text.len() > 64 * 1024 {
            return Err("Send a message smaller than 64 KiB");
        }
        Ok(Self(text.to_owned()))
    }
}

/// What the interface asks the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    Configure {
        agent: AgentId,
        change: Setting,
    },
    Chat {
        agent: AgentId,
    },
    Say {
        agent: AgentId,
        text: ChatMessage,
    },
    Rename {
        agent: AgentId,
        name: AgentName,
    },
    SubmitApp {
        agent: AgentId,
        submit: apps::Submit,
    },
    ExportApp {
        agent: AgentId,
        export: apps::Export,
    },
    RevertApp {
        agent: AgentId,
        target: apps::Target,
    },
    Install {
        agent: AgentId,
        files: std::collections::BTreeMap<String, String>,
    },
    /// Registers an agent. No checkout, session or model turn is needed.
    /// Use the host defaults when settings are omitted. Access to MCP
    /// servers always requires an explicit grant.
    Create {
        name: AgentName,
        purpose: Purpose,
        #[serde(default)]
        settings: Option<Settings>,
        #[serde(default)]
        servers: std::collections::BTreeSet<String>,
    },
    /// Lets `agent` use as much again as its cap today.
    AllowMore {
        agent: AgentId,
        expected: Allowance,
    },
    /// Stops starting turns for `agent`; its events queue.
    Pause {
        agent: AgentId,
    },
    /// Starts turns for `agent` again.
    Resume {
        agent: AgentId,
    },
    /// The person answered `agent`'s question `notice`: it hears the
    /// answer as an event, and the question goes.
    Answer {
        agent: AgentId,
        notice: NoticeId,
        answer: String,
    },
    /// The person read `agent`'s note `notice`: it goes.
    Dismiss {
        agent: AgentId,
        notice: NoticeId,
    },
    /// Cancel the specific schedule the person confirmed.
    Unschedule {
        agent: AgentId,
        schedule: ScheduleId,
    },
    /// The person sent `/command args` in a composer: fires `agent`'s
    /// command trigger of that name. `from` is the run it was typed in,
    /// if any.
    Command {
        agent: AgentId,
        command: String,
        #[serde(default)]
        args: String,
        #[serde(default)]
        from: Option<String>,
    },
}

impl Act {
    pub fn target(&self) -> Option<AgentId> {
        match self {
            Self::Create { .. } => None,
            Self::Chat { agent }
            | Self::Say { agent, .. }
            | Self::Configure { agent, .. }
            | Self::Rename { agent, .. }
            | Self::SubmitApp { agent, .. }
            | Self::ExportApp { agent, .. }
            | Self::RevertApp { agent, .. }
            | Self::Install { agent, .. }
            | Self::AllowMore { agent, .. }
            | Self::Pause { agent }
            | Self::Resume { agent }
            | Self::Answer { agent, .. }
            | Self::Dismiss { agent, .. }
            | Self::Unschedule { agent, .. }
            | Self::Command { agent, .. } => Some(*agent),
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::provider::{ModelOption, ModelTier};

    use super::*;

    #[test]
    fn default_model_in_prefers_live_fast_provider_model() {
        let google_models = vec![
            ModelOption {
                id: "gemini-2.5-pro".into(),
                name: Some("Gemini 2.5 Pro".into()),
                reasoning: true,
                context: 1_000_000,
                speeds: Vec::new(),
                efforts: Vec::new(),
                provider: "heiko-google".into(),
                provider_label: "Google AI".into(),
                tier: Some(ModelTier::Deep),
            },
            ModelOption {
                id: "gemini-2.5-flash".into(),
                name: Some("Gemini 2.5 Flash".into()),
                reasoning: true,
                context: 1_000_000,
                speeds: Vec::new(),
                efforts: Vec::new(),
                provider: "heiko-google".into(),
                provider_label: "Google AI".into(),
                tier: Some(ModelTier::Fast),
            },
        ];
        assert_eq!(default_model_in(&google_models), "gemini-2.5-flash");
        let settings = Settings::default();
        assert_eq!(settings.model_in(&google_models), "gemini-2.5-flash");

        let explicit = Settings {
            model: Some("gemini-2.5-pro".into()),
            ..Settings::default()
        };
        assert_eq!(explicit.model_in(&google_models), "gemini-2.5-pro");

        let overview = Overview {
            models: vec!["gemini-2.5-pro".into(), "gemini-2.5-flash".into()],
            default_model: Some("gemini-2.5-flash".into()),
            ..Overview::default()
        };
        assert_eq!(
            overview.available_models(),
            ["gemini-2.5-pro", "gemini-2.5-flash"]
        );
        assert_eq!(overview.default_model(), "gemini-2.5-flash");
    }

    #[test]
    fn trigger_kind_wire_json_roundtrips_and_rejects_invalid_shapes() {
        let cases = [
            (
                TriggerKind::Schedule(ScheduleCadence::Every {
                    every: "15m".parse().unwrap(),
                }),
                serde_json::json!({
                    "kind": "schedule",
                    "cadence": "every", "every": "15m",
                }),
            ),
            (
                TriggerKind::Schedule(ScheduleCadence::DailyAt {
                    at: "09:00".parse().unwrap(),
                    days: vec![Weekday::Mon, Weekday::Fri],
                }),
                serde_json::json!({
                    "kind": "schedule",
                    "cadence": "daily_at",
                    "at": "09:00",
                    "days": ["Mon", "Fri"],
                }),
            ),
            (
                TriggerKind::Poll(Poll {
                    source: "tool list".into(),
                    every: "5m".parse().unwrap(),
                    poll: PollSource::Tool {
                        name: "list".into(),
                        args: Some(serde_json::json!({ "limit": 10 })),
                    },
                }),
                serde_json::json!({
                    "kind": "poll",
                    "source": "tool list",
                    "every": "5m",
                    "poll": {"tool": {"name": "list", "args": { "limit": 10 }}},
                }),
            ),
            (
                TriggerKind::Poll(Poll {
                    source: "https://example.com".into(),
                    every: "5m".parse().unwrap(),
                    poll: PollSource::Http(
                        serde_json::json!({ "url": "https://example.com" }),
                    ),
                }),
                serde_json::json!({
                    "kind": "poll",
                    "source": "https://example.com",
                    "every": "5m",
                    "poll": {"http": { "url": "https://example.com" }},
                }),
            ),
        ];
        for (kind, expected_json) in cases {
            assert_eq!(serde_json::to_value(&kind).unwrap(), expected_json);
            assert_eq!(
                serde_json::from_value::<TriggerKind>(expected_json).unwrap(),
                kind
            );
        }
        for invalid in [
            serde_json::json!({ "kind": "schedule" }),
            serde_json::json!({ "kind": "schedule", "cadence": "every", "every": "1h", "at": "09:00" }),
            serde_json::json!({ "kind": "schedule", "cadence": "every", "every": "1h", "days": ["Mon"] }),
            serde_json::json!({ "kind": "poll", "source": "s", "every": "5m" }),
            serde_json::json!({ "kind": "poll", "source": "s", "every": "1s", "poll":{"tool":{"name":"t"}} }),
            serde_json::json!({ "kind": "poll", "source": "s", "every": "2m", "poll":{"tool":{"name":"t"},"http":{}} }),
            serde_json::json!({
                "kind": "poll",
                "source": "s",
                "every": "5m",
                "tool": "t",
                "poll": {"http": { "url": "https://example.com" }},
            }),
        ] {
            assert!(
                serde_json::from_value::<TriggerKind>(invalid.clone()).is_err(),
                "expected invalid wire shape to fail: {invalid}"
            );
        }
    }
}
