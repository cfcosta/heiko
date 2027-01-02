//! Agents have a stable identity, an inbox and optional Luau code.
//! Sessions are opened on demand. The host keeps the roster, packages
//! and timer state independently of any checkout or chat.
//!
//! - [`Overview`], [`Agent`], [`Trigger`]: the agents as
//!   the host last read them, for every interface.
//! - [`Settings`] holds a model choice, delivery window and token budget.
//! - [`Act`]: what the interface asks the host.
//! - [`event`]: the message an agent's events reach it as.

#[cfg(feature = "host")]
mod agents;
#[cfg(feature = "testing")]
pub use agents::adopt_change;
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
        DeliveryControl,
        Last,
        MAX_TEXT,
        MessageText,
        NAME,
        Notice,
        NoticeId,
        NoticeKind,
        Overview,
        Plan,
        Purpose,
        ScheduleId,
        Scheduled,
        SecretName,
        Settings,
        Status,
        TimerAction,
        Trigger,
        TriggerKind,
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
pub use registry::{Poll, PollSource, Resource};
#[cfg(feature = "host")]
pub mod resource;
#[cfg(feature = "host")]
pub mod roster;
#[cfg(feature = "host")]
pub mod sandbox;
pub mod shown;
#[cfg(feature = "host")]
pub mod state;
pub mod ui;

#[cfg(feature = "host")]
pub use agents::{
    Agents,
    scheduled::{MAX_SCHEDULED, Made},
    talk::MAX_MESSAGE,
};
#[cfg(feature = "host")]
pub use half::AgentsHost;
/// The host's clock and local days (heiko-clock), which chats' and Luau
/// plugins' local times go by too.
#[cfg(feature = "host")]
pub use heiko_clock as clock;
use heiko_ui_plugin::agents::authored::{Entry, Program};
use serde::{Deserialize, Serialize};
pub use ui::AgentsUi;

/// The skill heiko ships for an agent writing itself.
pub const SKILL: &str = NAME;

/// The composer command that makes a new agent: `/agent <purpose>`.
pub const COMMAND: &str = "agent";

/// The file at an agent's root that declares what wakes it.
pub const ENTRY: &str = Program::ROOT.entry;

pub use heiko_ui_plugin::agents::COMPANY_APP;

/// The default lead agent name provisioned automatically when no agents exist.
pub const DEFAULT_LEAD_NAME: &str = "ceo";

/// The default lead agent purpose.
pub const DEFAULT_LEAD_PURPOSE: &str =
    "Coordinates your workspace and creates specialist agents when needed";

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

impl ChatMessage {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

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
    /// Change one default for future registrations without editing any agent.
    Defaults { change: Setting },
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
    /// The identity belongs to the whole operation. No payload can
    /// redirect work or carry a second target agent.
    For {
        agent: AgentId,
        operation: AgentAction,
    },
    /// An app belongs to no agent.
    App(AppAction),
}

/// What the person does in an app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AppAction {
    Submit(apps::Submit),
    Export(apps::Export),
    /// Brings the version before this one back, with the records as they are.
    Undo(apps::Target),
    /// Writes in the app's chat.
    Say {
        app: apps::AppId,
        text: ChatMessage,
    },
    /// The person read the chat up to this message.
    Seen {
        app: apps::AppId,
        number: u64,
    },
    /// Whether the app may use one of the person's MCP servers. `None`
    /// forgets that it asked.
    Server {
        app: apps::AppId,
        server: String,
        #[serde(default)]
        allow: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentAction {
    Configure(Setting),
    Chat,
    Say(ChatMessage),
    Rename(AgentName),
    AllowMore(Allowance),
    Delivery(DeliveryControl),
    /// A text answer cannot grant repository access.
    Repository {
        notice: NoticeId,
        decision: heiko_ui_plugin::agents::work::RepositoryDecision,
    },
    Answer {
        notice: NoticeId,
        answer: MessageText,
    },
    Dismiss(NoticeId),
    Unschedule(ScheduleId),
    Command {
        command: String,
        #[serde(default)]
        args: String,
        #[serde(default)]
        from: Option<String>,
    },
}

impl AgentAction {
    pub fn for_agent(self, agent: AgentId) -> Act {
        Act::For {
            agent,
            operation: self,
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::provider::{ModelOption, ModelTier};

    use super::*;

    #[test]
    fn one_target_and_one_operation_are_required_for_existing_agents() {
        use serde_json::{from_value, json};
        let id = AgentId::allocate();
        let notice = NoticeId::allocate();
        let answer = json!({"act":"for","agent":id,"operation":{"answer":{"notice":notice,"answer":"  Yes  "}}});
        let act: Act = from_value(answer).unwrap();
        assert!(
            matches!(&act, Act::For {agent,operation:AgentAction::Answer {answer,..}} if *agent == id && answer.as_str()=="Yes")
        );
        for bad in [
            json!({"act":"for","operation":"chat"}),
            json!({"act":"for","agent":id,"operation":{"answer":{"notice":notice,"answer":"   "}}}),
            json!({"act":"for","agent":id,"operation":{"answer":{"notice":notice,"answer":"yes","agent":id}}}),
            json!({"act":"for","agent":id,"operation":{"dismiss":notice,"delivery":"pause"}}),
            json!({"act":"create","agent":id,"name":"ada","purpose":"Take notes"}),
        ] {
            assert!(from_value::<Act>(bad.clone()).is_err(), "{bad}");
        }
    }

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

    #[cfg(feature = "host")]
    #[test]
    fn program_rules_roundtrip_and_reject_invalid_shapes() {
        use crate::registry::Rule;
        let cases = [
            (
                Rule::Schedule(ScheduleCadence::Every {
                    every: "15m".parse().unwrap(),
                }),
                serde_json::json!({
                    "kind": "schedule",
                    "cadence": "every", "every": "15m",
                }),
            ),
            (
                Rule::Schedule(ScheduleCadence::DailyAt {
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
                Rule::Poll(Poll {
                    action: TimerAction::Wake,
                    every: "5m".parse().unwrap(),
                    poll: PollSource::Tool {
                        name: "list".into(),
                        args: Some(serde_json::json!({ "limit": 10 })),
                    },
                }),
                serde_json::json!({
                    "kind": "poll", "action": "wake",
                    "every": "5m",
                    "poll": {"tool": {"name": "list", "args": { "limit": 10 }}},
                }),
            ),
        ];
        for (kind, expected_json) in cases {
            assert_eq!(serde_json::to_value(&kind).unwrap(), expected_json);
            assert_eq!(
                serde_json::from_value::<Rule>(expected_json).unwrap(),
                kind
            );
        }
        for invalid in [
            serde_json::json!({ "kind": "schedule" }),
            serde_json::json!({ "kind": "schedule", "cadence": "every", "every": "1h", "at": "09:00" }),
            serde_json::json!({ "kind": "schedule", "cadence": "every", "every": "1h", "days": ["Mon"] }),
            serde_json::json!({ "kind": "poll", "action":"wake", "every": "5m" }),
            serde_json::json!({ "kind": "poll", "action":"wake", "every": "1s", "poll":{"tool":{"name":"t"}} }),
            serde_json::json!({ "kind": "poll", "action":"wake", "every": "2m", "poll":{"tool":{"name":"t"},"http":{}} }),
            serde_json::json!({
                "kind": "poll", "action":"wake",
                "every": "5m",
                "tool": "t",
                "poll": {"http": { "url": "https://example.com" }},
            }),
        ] {
            assert!(
                serde_json::from_value::<Rule>(invalid.clone()).is_err(),
                "expected invalid wire shape to fail: {invalid}"
            );
        }
    }
}
