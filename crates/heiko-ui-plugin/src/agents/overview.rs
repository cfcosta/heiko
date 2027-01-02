//! The same overview is published by the host, cached by each client,
//! and consumed by agent screens and settings.

use heiko_ai::responses::request::ReasoningEffort;
use heiko_clock::{Interval, ScheduleCadence};
use serde::{Deserialize, Serialize};

use super::{AgentId, Notice, Scheduled, TimerAction};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryControl {
    Pause,
    Resume,
}

/// Extra tokens explicitly granted for one usage interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyGrant {
    pub since: i64,
    pub tokens: u64,
}

/// The allowance the person saw. Only a matching grant and base can
/// authorize one further increase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allowance {
    pub daily_cap: u64,
    pub grant: DailyGrant,
}

impl Allowance {
    pub fn limit(self) -> u64 {
        self.daily_cap.saturating_add(self.grant.tokens)
    }

    pub fn increased(self) -> Option<DailyGrant> {
        let tokens = self.limit();
        tokens.checked_add(self.daily_cap)?;
        (self.daily_cap > 0).then_some(DailyGrant {
            tokens,
            ..self.grant
        })
    }
}

/// The host plugin's name, for both its halves.
pub const NAME: &str = "heiko-agents";

/// The app that is heiko's first page (ADR 0098).
pub const COMPANY_APP: &str = "company";

/// The settings target is also the workspace selected by navigation.
pub fn settings_link(agent: AgentId) -> crate::Link {
    crate::Link::page("settings").param("owner", agent.scope().to_string())
}

/// The model a new agent starts on: the plan's newest `luna`, its small
/// and cheap family, or the plan's first model when it has none.
pub fn default_model() -> String {
    let plan = heiko_ai::model::plan_models();
    plan.iter()
        .find(|model| {
            heiko_ai::model::family_version(&model.id)
                .is_some_and(|(family, _)| family == "luna")
        })
        .or(plan.first())
        .map_or_else(|| "gpt-6-luna".to_owned(), |model| model.id.clone())
}

/// The model a new agent starts on given live provider `models`: prefers
/// the first [`crate::provider::ModelTier::Fast`] model, then
/// the first available model, falling back to [`default_model`] when no
/// live models are reported.
pub fn default_model_in(models: &[crate::provider::ModelOption]) -> String {
    models
        .iter()
        .find(|model| model.tier == Some(crate::provider::ModelTier::Fast))
        .or_else(|| models.first())
        .map(|model| model.id.clone())
        .unwrap_or_else(default_model)
}

/// A trigger as shown to a person. Only the host receives instructions
/// for invoking tools or connecting to a service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    pub name: String,
    pub kind: TriggerKind,
    /// The last firing, in seconds since the epoch.
    pub last: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TriggerKind {
    Schedule {
        cadence: ScheduleCadence,
        next: Option<i64>,
    },
    Command {
        command: String,
        hint: Option<String>,
    },
    Message,
    Poll(PollStatus),
    Mcp {
        server: String,
        live: bool,
        error: Option<String>,
    },
}

/// Shared by the owner’s program tools and the person's agent page.
/// Only a display name crosses the boundary, never requests or responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PollStatus {
    pub source: String,
    pub every: Interval,
    pub action: TimerAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Where an agent stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    /// Waiting for what wakes it.
    Waiting,
    /// A turn of its conversation is going.
    Working,
    /// The person paused it: events queue, no turn starts.
    Paused,
    /// It used its day's cap: events queue until tomorrow, or until the
    /// person allows more.
    AtCap,
    /// No version of its `agent.luau` loads: nothing wakes it.
    Broken { error: String, paused: bool },
}

/// The latest thing that happened to an agent, for its sidebar row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    /// When, in seconds since the epoch.
    pub at: i64,
    pub line: String,
}

/// An agent, as the Agents page and its sidebar row show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub id: AgentId,
    /// A mutable display name.
    pub name: String,
    /// Instructions in the registered profile.
    pub purpose: String,
    pub status: Status,
    /// What wakes it, as its live version declares.
    pub triggers: Vec<Trigger>,
    /// The tokens it used today: input, output and cached together.
    pub used_today: u64,
    /// The increase allowed on top of the daily cap, since local midnight.
    pub grant: DailyGrant,
    /// Events waiting for its next turn.
    pub queued: usize,
    #[serde(default)]
    pub last: Option<Last>,
    /// Effective settings, including the model chosen for this host.
    #[serde(flatten)]
    pub settings: Settings,
    /// The id of the chat it talks in, once its first turn made it:
    /// what its row and its card open.
    #[serde(default)]
    pub chat: Option<String>,
    /// Names in this agent’s private key store. Values stay on the host.
    #[serde(default)]
    pub secrets: std::collections::BTreeSet<super::SecretName>,
    /// Why MCP servers using stdio cannot run on this machine.
    #[serde(default)]
    pub sandbox: Option<String>,
    /// What it left for the person and they have not dealt with yet:
    /// its notes and its questions, oldest first.
    #[serde(default)]
    pub notices: Vec<Notice>,
    /// What it scheduled for itself from its conversation, soonest
    /// first.
    #[serde(default)]
    pub scheduled: Vec<Scheduled>,
}

/// One shared assignment, seen from either side of the conversation.
/// The brief's details stay in the recipient's tracker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub sender: super::work::Sender,
    pub recipient: AgentId,
    pub title: String,
    pub delivery: Delivery,
}

/// Only a delivered assignment has an issue to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Delivery {
    Waiting,
    Retrying,
    Assigned {
        issue: super::work::IssueId,
        answer: Option<super::MessageText>,
    },
}

/// The agents as the host last read them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Overview {
    /// By name.
    pub agents: Vec<Agent>,
    /// Published views, by ID. Source and private data stay on the host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<super::apps::App>,
    /// The chat of each app that has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chats: Vec<super::chat::AppChat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handoffs: Vec<Handoff>,
    /// Model IDs offered by signed-in providers; empty falls back to
    /// the static OpenAI plan list.
    #[serde(default)]
    pub models: Vec<String>,
    /// Default model for new agents from live providers; `None` falls
    /// back to [`default_model`].
    #[serde(default)]
    pub default_model: Option<String>,
}

impl Overview {
    pub fn chat(
        &self,
        id: &super::apps::AppId,
    ) -> Option<&super::chat::AppChat> {
        self.chats.iter().find(|chat| chat.app == *id)
    }

    /// The app in whose chat the session `run` answers.
    pub fn app_of(
        &self,
        run: &heiko_agent::tool::RunId,
    ) -> Option<&super::apps::App> {
        let chat = self.chats.iter().find(|c| c.sessions.contains(run))?;
        self.app(&chat.app)
    }

    /// The current name of who gave work. None once an agent is gone.
    pub fn sender<'a>(
        &'a self,
        sender: &'a super::work::Sender,
    ) -> Option<&'a str> {
        use super::work::Sender;
        match sender {
            Sender::Agent(agent) => {
                self.owner(agent.scope()).map(|agent| agent.name.as_str())
            }
            Sender::App(app) => {
                Some(self.app(app).map_or(app.as_str(), |app| app.view.title()))
            }
        }
    }

    /// Models the agent UI offers to pick from: live provider models when
    /// reported, else the static plan list.
    pub fn available_models(&self) -> Vec<String> {
        if !self.models.is_empty() {
            return self.models.clone();
        }
        heiko_ai::model::plan_models()
            .into_iter()
            .map(|plan| plan.id.clone())
            .collect()
    }

    /// Default model for a new agent in the UI.
    pub fn default_model(&self) -> String {
        self.default_model.clone().unwrap_or_else(default_model)
    }

    /// Identity is shared by all of an agent's sessions.
    pub fn owner(&self, scope: crate::OwnerId) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.id.scope() == scope)
    }

    /// The agents with cards to answer: one, or all of them for `Nobody`.
    pub fn notice_agents(
        &self,
        scope: crate::OwnerId,
    ) -> impl Iterator<Item = &Agent> {
        self.agents.iter().filter(move |agent| {
            !agent.notices.is_empty()
                && scope.agent().is_none_or(|id| id == agent.id)
        })
    }

    pub fn app(&self, id: &super::apps::AppId) -> Option<&super::apps::App> {
        self.apps.iter().find(|app| &app.target.app == id)
    }

    pub fn agent(&self, name: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.name == name)
    }
}

/// The agent’s model, delivery window and daily allowance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Its model; `None` is [`default_model`].
    pub model: Option<String>,
    pub effort: ReasoningEffort,
    /// The most it may use a day, in tokens: input, output and cached
    /// together.
    pub daily_cap: u64,
    /// How long an event waits for others to come with it, in seconds.
    pub window_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: None,
            effort: ReasoningEffort::Low,
            daily_cap: 1_000_000,
            window_secs: 30,
        }
    }
}

impl Settings {
    /// The model it runs on, resolving an unset model against live
    /// provider `models`.
    pub fn model_in(&self, models: &[crate::provider::ModelOption]) -> String {
        self.model
            .clone()
            .unwrap_or_else(|| default_model_in(models))
    }
}

impl Status {
    /// The next delivery action is independent of any load or meter error.
    pub fn delivery_control(&self) -> DeliveryControl {
        match self {
            Self::Paused | Self::Broken { paused: true, .. } => {
                DeliveryControl::Resume
            }
            Self::Waiting
            | Self::Working
            | Self::AtCap
            | Self::Broken { paused: false, .. } => DeliveryControl::Pause,
        }
    }

    /// The state in a word or two, as its pill says it.
    pub fn label(&self) -> &'static str {
        match self {
            Status::Waiting => "waiting",
            Status::Working => "working",
            Status::Paused => "paused",
            Status::AtCap => "at its cap",
            Status::Broken { .. } => "broken",
        }
    }
}

impl Agent {
    pub fn allowance(&self) -> Allowance {
        Allowance {
            daily_cap: self.settings.daily_cap,
            grant: self.grant,
        }
    }

    pub fn extension(&self) -> Option<Allowance> {
        let allowance = self.allowance();
        (self.status == Status::AtCap && allowance.increased().is_some())
            .then_some(allowance)
    }

    /// Whether it waits on the person: it spent its day, nothing loads
    /// to wake it, or it left them a note or a question.
    pub fn needs_you(&self) -> bool {
        self.waits_on_you() > 0
    }

    /// How many things of its wait on the person: its notes and
    /// questions, and its state when it spent its day or nothing loads.
    pub fn waits_on_you(&self) -> usize {
        let state =
            matches!(self.status, Status::AtCap | Status::Broken { .. });
        self.notices.len() + usize::from(state)
    }

    /// When the first of its triggers, or of what it scheduled itself,
    /// fires next, if any says.
    pub fn next(&self) -> Option<i64> {
        self.triggers
            .iter()
            .filter_map(Trigger::next)
            .chain(self.scheduled.iter().map(|scheduled| scheduled.timer.next))
            .min()
    }

    /// The share of today's cap it used, from 0 to 1.
    pub fn used_share(&self) -> f32 {
        let cap = self.allowance().limit();
        if cap == 0 {
            return 1.0;
        }
        (self.used_today as f64 / cap as f64).min(1.0) as f32
    }

    /// Its local command names and argument hints. The composer qualifies each by agent.
    pub fn commands(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.triggers
            .iter()
            .filter_map(|trigger| match &trigger.kind {
                TriggerKind::Command { command, hint } => {
                    Some((command.as_str(), hint.as_deref()))
                }
                _ => None,
            })
    }
}

impl Trigger {
    /// What wakes it, in a few words: `every 15m`, `09:00 Mon Fri`,
    /// `/triage:milo <number>`.
    pub fn label(&self, agent: &str) -> String {
        match &self.kind {
            TriggerKind::Schedule { cadence, .. } => cadence.label(),
            TriggerKind::Command { command, hint } => match hint {
                Some(hint) => format!("/{command}:{agent} {hint}"),
                None => format!("/{command}:{agent}"),
            },
            TriggerKind::Poll(PollStatus { source, every, .. }) => {
                format!("{source} every {every}")
            }
            TriggerKind::Mcp { server, .. } => format!("{server} resource"),
            TriggerKind::Message => "messages from agents".to_owned(),
        }
    }

    pub fn next(&self) -> Option<i64> {
        match self.kind {
            TriggerKind::Schedule { next, .. }
            | TriggerKind::Poll(PollStatus { next, .. }) => next,
            _ => None,
        }
    }

    /// Show when a check is due in the viewing device's local time.
    pub fn next_check(&self) -> Option<String> {
        let TriggerKind::Poll(status) = &self.kind else {
            return None;
        };
        Some(heiko_clock::local(&heiko_clock::SystemClock, status.next?))
    }

    pub fn error(&self) -> Option<&str> {
        match &self.kind {
            TriggerKind::Poll(PollStatus { error, .. })
            | TriggerKind::Mcp { error, .. } => error.as_deref(),
            _ => None,
        }
    }

    pub fn live(&self) -> Option<bool> {
        match self.kind {
            TriggerKind::Mcp { live, .. } => Some(live),
            _ => None,
        }
    }

    pub fn connection(&self) -> Option<&'static str> {
        match self.kind {
            TriggerKind::Mcp { live, .. } => {
                Some(if live { "watching" } else { "not watching" })
            }
            _ => None,
        }
    }

    /// Its kind, as a tag says it.
    pub fn kind_label(&self) -> &'static str {
        match &self.kind {
            TriggerKind::Schedule { .. } => "schedule",
            TriggerKind::Command { .. } => "command",
            TriggerKind::Poll(status) => match status.action {
                TimerAction::Wake => "Wakes agent",
                TimerAction::Notify => "Inbox notice",
            },
            TriggerKind::Mcp { .. } => "mcp",
            TriggerKind::Message => "message",
        }
    }
}
