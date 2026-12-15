//! heiko-agents: agents, each a conversation that never ends in a
//! repository of its own, woken by the events it declares
//! ([ADR 0037](../../../docs/decisions/0037-agents.md)). The interface half
//! is always compiled; loading an agent's `src/agent.luau`, firing its
//! triggers and starting its turns are behind the `host` feature (enabled
//! by default, ADR 0030).
//!
//! - [`Overview`], [`Agent`], [`Trigger`], [`Version`]: the agents as
//!   the host last read them, for every interface.
//! - [`Settings`]: what the person set for an agent, outside its
//!   repository: its model and the most it may use a day.
//! - [`Act`]: what the interface asks the host.
//! - [`event`]: the message an agent's events reach it as.

#[cfg(feature = "host")]
mod agents;
pub mod alert;
#[cfg(feature = "host")]
pub mod artifacts;
#[cfg(feature = "host")]
pub mod creation;
#[cfg(feature = "host")]
pub mod env;
pub mod event;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
pub mod poll;
#[cfg(feature = "host")]
pub mod registry;
pub mod repository;
#[cfg(feature = "host")]
pub mod resource;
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
    scheduled::{
        MAX_SCHEDULED,
        Made,
        NonEmptyTrimmedString,
        Plan,
        PlanWhen,
        ScheduleName,
    },
    talk::{MAX_HOPS, MAX_MESSAGE, MAX_TEXT, message_data},
};
#[cfg(feature = "host")]
pub use half::AgentsHost;
/// The host's clock and local days (heiko-clock), which chats' and Luau
/// plugins' local times go by too.
#[cfg(feature = "host")]
pub use heiko_clock as clock;
/// One case of an agent's tests, as a Luau plugin's come out.
pub use heiko_luau_plugins::TestResult;
/// The directory under heiko's data directory where agents live, one
/// repository each.
pub use repository::ROOT;
use serde::{Deserialize, Serialize};
pub use ui::AgentsUi;

/// An agent's repository as a package (ADR 0051): `heiko.toml`, its entry
/// `src/agent.luau`, required as `agent`, with its modules beside it and
/// its tests under `tests/`.
#[cfg(feature = "host")]
pub const AGENT: heiko_ui_plugin::luau::Root = heiko_ui_plugin::luau::Root {
    entry: ENTRY,
    module: "agent",
    subject: "_agent",
};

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

/// Writes `text` to `path` whole or not at all: to a file beside it,
/// then over it, through tokio's files.
#[cfg(feature = "host")]
pub(crate) async fn write_atomic(
    path: &std::path::Path,
    text: &str,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let partial = path.with_extension("partial");
    tokio::fs::write(&partial, text).await?;
    tokio::fs::rename(partial, path).await
}

/// The host plugin's name, for both its halves.
pub const NAME: &str = "heiko-agents";

/// The kind of heiko's own repository an agent's is (`RepoKind::kind`).
pub const KIND: &str = "agent";

/// The skill heiko ships for an agent writing itself.
pub const SKILL: &str = "heiko-agents";

/// The composer command that makes a new agent: `/agent <purpose>`.
pub const COMMAND: &str = "agent";

/// The file at an agent's root that declares what wakes it.
pub const ENTRY: &str = "src/agent.luau";

/// Whether `name` can name an agent, and so its repository: lower-case
/// letters, digits and dashes, starting with a letter, at most 40.
pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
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
/// the first [`heiko_ui_plugin::provider::ModelTier::Fast`] model, then
/// the first available model, falling back to [`default_model`] when no
/// live models are reported.
pub fn default_model_in(
    models: &[heiko_ui_plugin::provider::ModelOption],
) -> String {
    models
        .iter()
        .find(|model| {
            model.tier == Some(heiko_ui_plugin::provider::ModelTier::Fast)
        })
        .or_else(|| models.first())
        .map(|model| model.id.clone())
        .unwrap_or_else(default_model)
}

/// The effort a new agent starts at.
pub const DEFAULT_EFFORT: &str = "low";

/// What wakes an agent, as its `src/agent.luau` declares it, with when it
/// last fired and when it fires next.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trigger {
    /// Its key in `triggers`: what events from it are named by.
    pub name: String,
    pub kind: TriggerKind,
    /// When it last fired, in seconds since the epoch.
    #[serde(default)]
    pub last: Option<i64>,
    /// When it fires next, for a schedule or a poll.
    #[serde(default)]
    pub next: Option<i64>,
    /// Why it did not fire when it last tried: a poll whose request or
    /// whose `key` failed, a stream that lost its connection or whose
    /// `parse` failed.
    #[serde(default)]
    pub error: Option<String>,
    /// For a stream, whether its connection is open now.
    #[serde(default)]
    pub live: Option<bool>,
}

/// A day of the week as schedules write it (`Mon` to `Sun`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mon => "Mon",
            Self::Tue => "Tue",
            Self::Wed => "Wed",
            Self::Thu => "Thu",
            Self::Fri => "Fri",
            Self::Sat => "Sat",
            Self::Sun => "Sun",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "Mon" => Ok(Self::Mon),
            "Tue" => Ok(Self::Tue),
            "Wed" => Ok(Self::Wed),
            "Thu" => Ok(Self::Thu),
            "Fri" => Ok(Self::Fri),
            "Sat" => Ok(Self::Sat),
            "Sun" => Ok(Self::Sun),
            other => Err(format!("`{other}` is not a day: Mon to Sun")),
        }
    }
}

/// How a schedule trigger fires: every interval, or at a local time on
/// chosen days of the week.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleCadence {
    /// Every interval, like `"15m"`.
    Every(String),
    /// At a local time (`"09:00"`) on some days of the week (`Mon` to
    /// `Sun`); empty is every day.
    DailyAt { at: String, days: Vec<Weekday> },
}

impl ScheduleCadence {
    #[cfg(feature = "host")]
    pub(crate) fn as_policy_parts(
        &self,
    ) -> (Option<String>, Option<String>, Vec<String>) {
        match self {
            Self::Every(every) => (Some(every.clone()), None, Vec::new()),
            Self::DailyAt { at, days } => (
                None,
                Some(at.clone()),
                days.iter().map(|day| day.as_str().to_owned()).collect(),
            ),
        }
    }
}

/// What a poll trigger calls on each interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollSource {
    /// A tool call, with optional JSON arguments.
    Tool {
        name: String,
        args: Option<serde_json::Value>,
    },
    /// An HTTP request spec, its secrets as markers (`{ "$secret": name }`).
    Http(serde_json::Value),
}

/// What kind of thing wakes an agent (ADR 0037's table). Step 1 fires
/// schedules and commands; the others are declared now so what the
/// interface reads keeps its shape as they come.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "TriggerKindWire", into = "TriggerKindWire")]
pub enum TriggerKind {
    /// Every interval (`every = "15m"`), or at a local time
    /// (`at = "09:00"`) on some days of the week.
    Schedule(ScheduleCadence),
    /// `/<command> args` in any composer.
    Command {
        command: String,
        hint: Option<String>,
    },
    /// A tool or an HTTP request, every interval, once per new item.
    /// `source` names it for a person; `poll` is what the host calls.
    Poll {
        source: String,
        every: String,
        poll: PollSource,
    },
    /// A stream it keeps open: server-sent events or a websocket. Its
    /// `parse` turns each frame into an event, or into nothing.
    Stream {
        url: String,
        via: StreamVia,
        /// Sent as it opens, its secrets as markers
        /// (`{ "$secret": name }`).
        headers: Option<serde_json::Value>,
    },
    /// An MCP server's resource, through `resources/subscribe`.
    Mcp { server: String, uri: String },
    /// Another agent's messages.
    Message,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TriggerKindWire {
    Schedule {
        #[serde(default)]
        every: Option<String>,
        #[serde(default)]
        at: Option<String>,
        #[serde(default)]
        days: Vec<Weekday>,
    },
    Command {
        command: String,
        #[serde(default)]
        hint: Option<String>,
    },
    Poll {
        source: String,
        every: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        http: Option<serde_json::Value>,
    },
    Stream {
        url: String,
        #[serde(default)]
        via: StreamVia,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<serde_json::Value>,
    },
    Mcp {
        server: String,
        uri: String,
    },
    Message,
}

impl From<TriggerKind> for TriggerKindWire {
    fn from(kind: TriggerKind) -> Self {
        match kind {
            TriggerKind::Schedule(ScheduleCadence::Every(every)) => {
                Self::Schedule {
                    every: Some(every),
                    at: None,
                    days: Vec::new(),
                }
            }
            TriggerKind::Schedule(ScheduleCadence::DailyAt { at, days }) => {
                Self::Schedule {
                    every: None,
                    at: Some(at),
                    days,
                }
            }
            TriggerKind::Command { command, hint } => {
                Self::Command { command, hint }
            }
            TriggerKind::Poll {
                source,
                every,
                poll,
            } => match poll {
                PollSource::Tool { name, args } => Self::Poll {
                    source,
                    every,
                    tool: Some(name),
                    args,
                    http: None,
                },
                PollSource::Http(spec) => Self::Poll {
                    source,
                    every,
                    tool: None,
                    args: None,
                    http: Some(spec),
                },
            },
            TriggerKind::Stream { url, via, headers } => {
                Self::Stream { url, via, headers }
            }
            TriggerKind::Mcp { server, uri } => Self::Mcp { server, uri },
            TriggerKind::Message => Self::Message,
        }
    }
}

impl TryFrom<TriggerKindWire> for TriggerKind {
    type Error = &'static str;

    fn try_from(wire: TriggerKindWire) -> Result<Self, Self::Error> {
        match wire {
            TriggerKindWire::Schedule { every, at, days } => {
                match (every, at) {
                    (Some(every), None) if days.is_empty() => {
                        Ok(Self::Schedule(ScheduleCadence::Every(every)))
                    }
                    (Some(_), None) => {
                        Err("a schedule's `days` go with `at`, not `every`")
                    }
                    (None, Some(at)) => {
                        Ok(Self::Schedule(ScheduleCadence::DailyAt {
                            at,
                            days,
                        }))
                    }
                    (Some(_), Some(_)) => {
                        Err("a schedule is `every` or `at`, not both")
                    }
                    (None, None) => Err("a schedule needs `every` or `at`"),
                }
            }
            TriggerKindWire::Command { command, hint } => {
                Ok(Self::Command { command, hint })
            }
            TriggerKindWire::Poll {
                source,
                every,
                tool,
                args,
                http,
            } => {
                let poll = match (tool, http) {
                    (Some(name), None) => PollSource::Tool { name, args },
                    (None, Some(spec)) => PollSource::Http(spec),
                    (Some(_), Some(_)) => {
                        return Err("a poll is `tool` or `http`, not both");
                    }
                    (None, None) => {
                        return Err("a poll needs `tool` or `http`");
                    }
                };
                Ok(Self::Poll {
                    source,
                    every,
                    poll,
                })
            }
            TriggerKindWire::Stream { url, via, headers } => {
                Ok(Self::Stream { url, via, headers })
            }
            TriggerKindWire::Mcp { server, uri } => {
                Ok(Self::Mcp { server, uri })
            }
            TriggerKindWire::Message => Ok(Self::Message),
        }
    }
}

/// What a stream trigger reads.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum StreamVia {
    /// Server-sent events (`text/event-stream`), over HTTP.
    #[default]
    Sse,
    /// A websocket's messages.
    Websocket,
}

/// A version of an agent's `src/agent.luau`: a commit of its trunk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub commit: String,
    /// The commit's first line.
    pub summary: String,
    pub tests: Vec<TestResult>,
    /// Whether it is the version whose triggers fire.
    pub live: bool,
    /// Why it never went live: it did not load, or its tests failed.
    #[serde(default)]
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
    /// No version of its `src/agent.luau` loads: nothing wakes it.
    Broken { error: String },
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
    /// Its name, which is its repository's.
    pub name: String,
    /// What it is for, from its first message or its `AGENTS.md`.
    pub purpose: String,
    pub status: Status,
    /// What wakes it, as its live version declares.
    pub triggers: Vec<Trigger>,
    /// Its latest versions, newest first.
    pub versions: Vec<Version>,
    /// The tokens it used today: input, output and cached together.
    pub used_today: u64,
    /// The tokens it may use today: its cap, and what the person allowed
    /// on top of it.
    pub cap_today: u64,
    /// Events waiting for its next turn.
    pub queued: usize,
    #[serde(default)]
    pub last: Option<Last>,
    pub model: String,
    pub effort: String,
    /// The id of the chat it talks in, once its first turn made it:
    /// what its row and its card open.
    #[serde(default)]
    pub chat: Option<String>,
    /// The secrets its live version's triggers name, and whether heiko's
    /// secret store holds each: its page asks the person for the rest.
    #[serde(default)]
    pub secrets: Vec<SecretState>,
    /// Why its commands cannot run, when they cannot: its command tools
    /// are off without a sandbox to run in.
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

/// A schedule an agent made itself with its `schedule` tool (ADR 0037),
/// kept in heiko's state rather than its `src/agent.luau`: once, or again and
/// again. It fires an event from the trigger `name`, of kind
/// [`event::Kind::Scheduled`], with its note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheduled {
    /// Its own among the agent's schedules and triggers: what an event
    /// from it, and cancelling it, name.
    pub name: String,
    /// What the agent left itself for then.
    pub note: String,
    pub when: When,
    /// When it fires next, in seconds since the epoch.
    pub next: i64,
    /// When it last fired, for one that repeats.
    #[serde(default)]
    pub last: Option<i64>,
}

/// When a [`Scheduled`] fires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    /// Once, at this time, in seconds since the epoch; then it goes.
    Once { at: i64 },
    /// Every interval, like `"15m"`.
    Every { every: String },
    /// At a local time, like `"09:00"`, on some days of the week (`Mon`
    /// to `Sun`); empty is every day.
    Daily {
        at: String,
        #[serde(default)]
        days: Vec<String>,
    },
}

/// Something an agent left for the person (ADR 0037): a note
/// (`notify`), kept until they dismiss it, or a question (`ask`), kept
/// until they answer it. The answer reaches the agent as an event
/// ([`event::Kind::Answer`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Its own among the agent's: what an answer or a dismissal names.
    pub id: String,
    /// When it was left, in seconds since the epoch.
    pub at: i64,
    pub text: String,
    /// For a question, the answers it offers, none meaning any; for a
    /// note, nothing.
    #[serde(default)]
    pub choices: Option<Vec<String>>,
}

impl Notice {
    /// Whether it is a question, waiting for an answer.
    pub fn asks(&self) -> bool {
        self.choices.is_some()
    }
}

/// A secret an agent names, by name only: its value never leaves heiko's
/// secret store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretState {
    pub name: String,
    /// The store holds a value for it.
    pub set: bool,
}

/// The agents as the host last read them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Overview {
    /// By name.
    pub agents: Vec<Agent>,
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

    pub fn agent(&self, name: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    /// The agent named `name` whose conversation the run `run` is: the
    /// chat it talks in, not a chat or sub-agent beside it.
    pub fn agent_of_chat(&self, name: &str, run: &str) -> Option<&Agent> {
        self.agent(name)
            .filter(|agent| agent.chat.as_deref() == Some(run))
    }
}

/// What the host knows of one project: the agent it is, by name, when
/// it is an agent's. An agent's repository is a project of that one
/// repository, under an id of its own; the name finds the agent in the
/// [`Overview`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfProject {
    pub agent: Option<String>,
}

/// What the person set for an agent: heiko-agents' settings, each agent's
/// a repository's copy (ADR 0029), kept in heiko's data and not in the
/// agent's repository, so the agent cannot change them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Its model; `None` is [`default_model`].
    pub model: Option<String>,
    /// Its effort; `None` is [`DEFAULT_EFFORT`].
    pub effort: Option<String>,
    /// The most it may use a day, in tokens: input, output and cached
    /// together.
    pub daily_cap: u64,
    /// How long an event waits for others to come with it, in seconds.
    pub window_secs: u64,
    /// The tokens the person allowed on top of the cap, for
    /// [`Self::extra_day`] only.
    pub extra_today: u64,
    /// The day, `YYYY-MM-DD` in the host's local time, that
    /// [`Self::extra_today`] is for.
    pub extra_day: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: None,
            effort: None,
            daily_cap: 1_000_000,
            window_secs: 30,
            extra_today: 0,
            extra_day: None,
        }
    }
}

impl Settings {
    /// The model it runs on.
    pub fn model(&self) -> String {
        self.model.clone().unwrap_or_else(default_model)
    }

    /// The model it runs on, resolving an unset model against live
    /// provider `models`.
    pub fn model_in(
        &self,
        models: &[heiko_ui_plugin::provider::ModelOption],
    ) -> String {
        self.model
            .clone()
            .unwrap_or_else(|| default_model_in(models))
    }

    /// The effort it runs at.
    pub fn effort(&self) -> &str {
        self.effort.as_deref().unwrap_or(DEFAULT_EFFORT)
    }

    /// The tokens it may use on `day` (`YYYY-MM-DD`): its cap, and what
    /// the person allowed on top for that day.
    pub fn cap_on(&self, day: &str) -> u64 {
        let extra = if self.extra_day.as_deref() == Some(day) {
            self.extra_today
        } else {
            0
        };
        self.daily_cap.saturating_add(extra)
    }
}

/// What the interface asks the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act {
    /// Makes a new agent, `name`, whose first message is `purpose`.
    /// What is not given takes [`Settings`]' defaults. `servers` are the
    /// person's MCP servers it starts with.
    Create {
        name: String,
        purpose: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        daily_cap: Option<u64>,
        #[serde(default)]
        window_secs: Option<u64>,
        #[serde(default)]
        servers: Vec<String>,
    },
    /// Lets `agent` use as much again as its cap today.
    AllowMore { agent: String },
    /// Stops starting turns for `agent`; its events queue.
    Pause { agent: String },
    /// Starts turns for `agent` again.
    Resume { agent: String },
    /// Saves `value` as the secret `name` in `agent`'s own secret store,
    /// for its requests alone. Its value is never shown back.
    SetSecret {
        agent: String,
        name: String,
        value: String,
    },
    /// Forgets `agent`'s secret `name`.
    RemoveSecret { agent: String, name: String },
    /// The person answered `agent`'s question `notice`: it hears the
    /// answer as an event, and the question goes.
    Answer {
        agent: String,
        notice: String,
        answer: String,
    },
    /// The person read `agent`'s note `notice`: it goes.
    Dismiss { agent: String, notice: String },
    /// The person cancelled what `agent` scheduled as `name`.
    Unschedule { agent: String, name: String },
    /// The person sent `/command args` in a composer: fires `agent`'s
    /// command trigger of that name. `from` is the run it was typed in,
    /// if any.
    Command {
        agent: String,
        command: String,
        #[serde(default)]
        args: String,
        #[serde(default)]
        from: Option<String>,
    },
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
                TriggerKind::Schedule(ScheduleCadence::Every("15m".into())),
                serde_json::json!({
                    "kind": "schedule",
                    "every": "15m",
                    "at": null,
                    "days": [],
                }),
            ),
            (
                TriggerKind::Schedule(ScheduleCadence::DailyAt {
                    at: "09:00".into(),
                    days: vec![Weekday::Mon, Weekday::Fri],
                }),
                serde_json::json!({
                    "kind": "schedule",
                    "every": null,
                    "at": "09:00",
                    "days": ["Mon", "Fri"],
                }),
            ),
            (
                TriggerKind::Poll {
                    source: "tool list".into(),
                    every: "5m".into(),
                    poll: PollSource::Tool {
                        name: "list".into(),
                        args: Some(serde_json::json!({ "limit": 10 })),
                    },
                },
                serde_json::json!({
                    "kind": "poll",
                    "source": "tool list",
                    "every": "5m",
                    "tool": "list",
                    "args": { "limit": 10 },
                }),
            ),
            (
                TriggerKind::Poll {
                    source: "https://example.com".into(),
                    every: "5m".into(),
                    poll: PollSource::Http(
                        serde_json::json!({ "url": "https://example.com" }),
                    ),
                },
                serde_json::json!({
                    "kind": "poll",
                    "source": "https://example.com",
                    "every": "5m",
                    "http": { "url": "https://example.com" },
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
            serde_json::json!({ "kind": "schedule", "every": "1h", "at": "09:00" }),
            serde_json::json!({ "kind": "schedule", "every": "1h", "days": ["Mon"] }),
            serde_json::json!({ "kind": "poll", "source": "s", "every": "5m" }),
            serde_json::json!({
                "kind": "poll",
                "source": "s",
                "every": "5m",
                "tool": "t",
                "http": { "url": "https://example.com" },
            }),
        ] {
            assert!(
                serde_json::from_value::<TriggerKind>(invalid.clone()).is_err(),
                "expected invalid wire shape to fail: {invalid}"
            );
        }
    }
}
