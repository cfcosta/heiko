//! Commands available to a plugin with `uses.agents` in a named agent's turn.
//! The caller comes from the host. A peer can be sent a message or offered work.

pub mod apps;
pub mod authored;
pub mod github;
mod keys;
pub mod management;
mod overview;
mod schedule;
pub mod work;

pub use heiko_identity::{
    Actor,
    AgentId,
    Hop,
    NoticeId,
    Purpose,
    ScheduleId,
    SecretName,
};
pub use keys::{KeyEdit, KeyWriter};
pub use overview::*;
pub use schedule::{Plan, Scheduled, Timer, TimerAction, TimerName, When};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentName, registry::HostFuture};

/// The same private draft is visible on the team page and the agent's tracker.
pub fn inbox_draft_key(agent: AgentId) -> String {
    crate::client_surface::plugin_input_key(
        NAME,
        &format!("chat/{agent}"),
        false,
    )
}

/// Only a registered Inbox can receive an event from another agent or
/// request a checkout. The checkout inherits the request’s peer depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentSession {
    Work(Actor),
    /// Only the initial, host-admitted input may submit a report.
    Assigned(Actor),
    Inbox(Actor),
}

impl AgentSession {
    pub fn actor(self) -> Actor {
        match self {
            Self::Work(actor) | Self::Assigned(actor) | Self::Inbox(actor) => {
                actor
            }
        }
    }
}

/// The host resolves a roster entry before constructing a session. Every
/// built-in sees the same principal, even when its services are filtered.
/// Grants such as MCP connections are issued separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOwner {
    Personal,
    Agent {
        session: AgentSession,
        name: AgentName,
        purpose: Purpose,
    },
}

impl SessionOwner {
    pub fn work(profile: Identity, via: Option<Hop>) -> Self {
        Self::Agent {
            session: AgentSession::Work(Actor {
                id: profile.id,
                via,
            }),
            name: profile.name,
            purpose: profile.purpose,
        }
    }

    pub fn id(&self) -> crate::OwnerId {
        match self {
            Self::Personal => crate::OwnerId::Personal,
            Self::Agent { session, .. } => session.actor().id.scope(),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Personal => crate::OwnerId::PERSONAL_LABEL,
            Self::Agent { name, .. } => name.as_str(),
        }
    }
    pub fn is_inbox(&self) -> bool {
        matches!(
            self,
            Self::Agent {
                session: AgentSession::Inbox(_),
                ..
            }
        )
    }

    pub fn is_assigned(&self) -> bool {
        matches!(
            self,
            Self::Agent {
                session: AgentSession::Assigned(_),
                ..
            }
        )
    }

    pub fn actor(&self) -> Option<Actor> {
        match self {
            Self::Personal => None,
            Self::Agent { session, .. } => Some(session.actor()),
        }
    }
}

impl From<Identity> for SessionOwner {
    fn from(profile: Identity) -> Self {
        Self::work(profile, None)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    App(apps::Command),
    Program(authored::Command),
    Workspace(authored::Workspace),
    Notify {
        text: String,
    },
    Ask {
        question: String,
        #[serde(default)]
        choices: Vec<String>,
    },
    Waiting {},
    Peers {},
    Create {
        name: AgentName,
        purpose: Purpose,
    },
    Send {
        to: AgentName,
        text: String,
    },
    Handoff {
        to: AgentName,
        key: work::RequestKey,
        brief: work::Brief,
        app: Option<apps::Target>,
    },
    Receipt {
        key: work::RequestKey,
    },
    Reply {
        request: work::Request,
        summary: MessageText,
    },
    Schedule {
        plan: Plan,
    },
    Scheduled {},
    Unschedule {
        name: TimerName,
    },
}

/// Canonical namespace of a configured MCP server. Tool lookup still
/// resolves against the connections granted to the current agent.
pub fn mcp_namespace(server: &str) -> String {
    format!("mcp__{}", server.replace('-', "_"))
}

/// Authority for one agent's MCP connections, issued by the host. It
/// cannot be decoded from a plugin request, a path or a saved session.
#[derive(Clone)]
pub struct ServerAccess {
    pub agent: AgentId,
    pub servers: std::collections::BTreeSet<String>,
    pub sandbox: Result<crate::RepoLauncher, String>,
}

pub trait AgentsControl: Send + Sync {
    /// Read the saved conversation without opening one or waking the agent.
    fn inbox(
        &self,
        agent: AgentId,
    ) -> HostFuture<'_, anyhow::Result<Option<heiko_agent::tool::RunId>>>;

    /// After async setup, admit only the still-pending automatic delivery.
    fn admit_inbox<'a>(
        &'a self,
        _actor: Actor,
        _run: &'a str,
        _request: crate::host::RequestId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async { anyhow::bail!("Inbox delivery is unavailable") })
    }

    /// Only the host can bind a remote to a snapshot of its local listing.
    fn request_repository(
        &self,
        _agent: AgentId,
        _request: work::RepositoryRequest,
    ) -> HostFuture<'_, anyhow::Result<NoticeId>> {
        Box::pin(async { anyhow::bail!("Repository requests are unavailable") })
    }

    /// Background work uses the same pause and daily spending limit
    /// as other autonomous turns. A read-only host grants no starts.
    fn admit_change(
        &self,
        _agent: AgentId,
        _work: work::Assignment,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { anyhow::bail!("Checkout work is unavailable") })
    }

    /// The session host binds these capabilities after checking the
    /// active caller. Neither is part of the generic command protocol.
    fn executor(
        &self,
        _agent: AgentId,
        _run: heiko_agent::tool::RunId,
    ) -> anyhow::Result<Box<dyn work::Execute>> {
        anyhow::bail!("Checkout reporting is unavailable")
    }

    fn supervisor(
        &self,
        _agent: AgentId,
        _run: heiko_agent::tool::RunId,
        _inbox: heiko_agent::tool::RunId,
    ) -> anyhow::Result<Box<dyn work::Supervise>> {
        anyhow::bail!("Checkout review is unavailable")
    }

    /// Under the host's exclusive claim, save any pending checkout
    /// outcome before another turn can replace it. Only the assigning
    /// host can prove this run's first input has settled.
    fn before_checkout_resume<'a>(
        &'a self,
        _agent: AgentId,
        _run: &'a heiko_agent::tool::RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async { anyhow::bail!("Checkout resumption is unavailable") })
    }

    /// An active registration's private workspace. Resolve from the session
    /// owner, never from a path supplied by a plugin.
    fn home(&self, actor: AgentId) -> Option<std::path::PathBuf>;

    fn server_access(&self, actor: AgentId) -> Option<ServerAccess>;

    /// `step` is the tool call that asks. A lifecycle hook has none.
    fn call<'a>(
        &'a self,
        actor: Actor,
        step: Option<apps::Step>,
        command: Command,
    ) -> HostFuture<'a, Result<Value, String>>;
}

/// Resolved from the installed roster each time a session opens.
/// A session persists just its owner's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: AgentId,
    pub name: AgentName,
    pub purpose: Purpose,
    pub servers: std::collections::BTreeSet<String>,
}

/// Read access for the session host. Plugins receive only their current
/// actor through the invocation's scoped services.
pub trait Directory: Send + Sync {
    /// Resolve the named workspace for a local file manager. This can
    /// read the filesystem. Call only on an explicit desktop request.
    fn workspace(&self, id: AgentId) -> Option<std::path::PathBuf>;
    fn lookup(&self, id: AgentId) -> Option<Identity>;
    fn settings(&self, id: AgentId) -> Option<Settings>;
    fn named(&self, name: &AgentName) -> Option<Identity>;
    fn list(&self) -> Vec<Identity>;
}

/// Longest note, question or offered choice, in characters.
pub const MAX_TEXT: usize = 4000;

/// A short note, question or handoff reply. Whitespace at the edges
/// has no meaning for display, duplicate detection or persistence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct MessageText(String);

impl MessageText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for MessageText {
    type Error = &'static str;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let text = value.trim();
        if text.is_empty() || text.chars().nth(MAX_TEXT).is_some() {
            return Err("Use 1 to 4000 characters of text");
        }
        Ok(Self(text.to_owned()))
    }
}

impl TryFrom<String> for MessageText {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

/// Persist and send the same notice to every client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub id: NoticeId,
    pub at: i64,
    pub text: MessageText,
    #[serde(flatten)]
    pub kind: NoticeKind,
}

impl Notice {
    pub fn asks(&self) -> bool {
        self.kind.asks()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NoticeKind {
    Note,
    /// Keep one outstanding occurrence per timer, independent of ordinary notes.
    Reminder {
        timer: ScheduleId,
    },
    Repository {
        request: work::RepositoryRequest,
    },
    FreeText,
    Choices {
        choices: Choices,
    },
}

impl NoticeKind {
    pub fn asks(&self) -> bool {
        matches!(
            self,
            Self::FreeText | Self::Choices { .. } | Self::Repository { .. }
        )
    }

    pub fn question(options: Vec<String>) -> Result<Self, String> {
        if options.is_empty() {
            Ok(Self::FreeText)
        } else {
            Ok(Self::Choices {
                choices: options.try_into()?,
            })
        }
    }

    pub fn accepts(&self, answer: &MessageText) -> bool {
        match self {
            Self::Note | Self::Reminder { .. } | Self::Repository { .. } => {
                false
            }
            Self::FreeText => true,
            Self::Choices { choices } => choices.0.contains(answer),
        }
    }
}

/// Nonempty set of answers in the order offered by the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>")]
pub struct Choices(Vec<MessageText>);

impl TryFrom<Vec<String>> for Choices {
    type Error = String;

    fn try_from(options: Vec<String>) -> Result<Self, Self::Error> {
        if options.is_empty() {
            return Err("Offer at least one choice".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        let answers = options
            .iter()
            .map(|choice| choice.trim())
            .filter(|choice| seen.insert(*choice))
            .map(MessageText::try_from)
            .collect::<Result<_, _>>()?;
        Ok(Self(answers))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{MAX_TEXT, MessageText, work::Answer};

    #[test]
    fn offered_answers_share_message_parsing_and_keep_the_first_spelling() {
        use super::NoticeKind;

        let offered = NoticeKind::question(vec![
            " yes ".into(),
            "no".into(),
            "yes".into(),
        ])
        .unwrap();
        assert_eq!(
            serde_json::to_value(&offered).unwrap()["choices"],
            json!(["yes", "no"])
        );
        assert!(offered.accepts(&MessageText::try_from("yes").unwrap()));
        assert!(!offered.accepts(&MessageText::try_from("maybe").unwrap()));
        assert!(NoticeKind::question(vec!["  ".into()]).is_err());
        assert!(NoticeKind::question(vec!["💬".repeat(MAX_TEXT + 1)]).is_err());
    }

    /// A result is a result: a proposal's summary has the same room and
    /// the same rule as a reply, in the command and in the stored answer.
    #[hegel::test(test_cases = 200)]
    fn a_proposal_takes_any_summary_that_a_reply_takes(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let part = tc.draw(gs::text().max_size(200));
        let times = tc.draw(gs::integers::<usize>().max_value(60));
        let summary = part.repeat(times);
        let request = json!({
            "sender": super::AgentId::allocate(), "key": "change",
        });
        let command = serde_json::from_value::<super::apps::Command>(json!({
            "op": "propose", "request": request,
            "files": {"app.luau": "return {}"}, "summary": summary,
        }));
        let reply = serde_json::from_value::<Answer>(
            json!({"kind": "reply", "summary": summary}),
        );
        let proposal = serde_json::from_value::<Answer>(
            json!({"kind": "proposal", "summary": summary}),
        );
        let accepted = MessageText::try_from(summary.as_str()).is_ok();
        tc.note(&format!("{} characters", summary.chars().count()));
        assert_eq!(command.is_ok(), accepted);
        assert_eq!(reply.is_ok(), accepted);
        assert_eq!(proposal.is_ok(), accepted);
    }

    #[test]
    fn message_text_trims_then_counts_characters_and_keeps_the_string_wire_format()
     {
        let full = "⏰".repeat(MAX_TEXT);
        let padded = format!("\n{full}\u{2003}");
        let text: MessageText = serde_json::from_value(json!(padded)).unwrap();
        assert_eq!(text.as_str(), full);
        assert_eq!(MessageText::try_from(padded.as_str()).unwrap(), text);
        let reply: Answer = Answer::Reply(text);
        let wire = json!({"kind": "reply", "summary": full});
        assert_eq!(serde_json::to_value(&reply).unwrap(), wire);
        assert_eq!(serde_json::from_value::<Answer>(wire).unwrap(), reply);
        for invalid in [" \n\u{2003}".to_owned(), format!("{full}x")] {
            assert!(MessageText::try_from(invalid.as_str()).is_err());
            assert!(
                serde_json::from_value::<MessageText>(json!(invalid)).is_err()
            );
        }
    }
}
