//! What an agent says to the person and to other agents (ADR 0037): its
//! notes and questions, the person's answers, which it hears as events,
//! and its messages to other agents.

use heiko_ui_plugin::agents::{
    Actor,
    Directory,
    work::{RepositoryDecision, RepositoryRequest, RepositoryReview},
};
use serde_json::json;

use super::{AgentId, Agents};
use crate::{
    Last,
    MessageText,
    Notice,
    NoticeId,
    NoticeKind,
    event::{Event, Kind},
    registry::Rule,
};

/// Ordinary notes roll over. Questions wait for an answer and reminders
/// have their own bounded queue.
const NOTES: usize = 20;

/// The longest message to another agent, in characters. One over its
/// message's inline data reaches it as an artifact (ADR 0037).
pub const MAX_MESSAGE: usize = 1_000_000;

/// An undismissed reminder is refreshed in its own slot. Fresh IDs
/// invalidate stale taps and make repeat occurrences visible to clients.
pub(super) struct Reminder {
    timer: crate::ScheduleId,
    previous: Option<usize>,
}

impl Reminder {
    pub(super) fn post(
        self,
        kept: &mut crate::state::Kept,
        at: i64,
        text: MessageText,
    ) {
        if let Some(index) = self.previous {
            kept.notices.remove(index);
        }
        kept.leave(at, text, NoticeKind::Reminder { timer: self.timer });
    }
}

impl crate::state::Kept {
    pub(super) fn reminder(
        &self,
        timer: crate::ScheduleId,
    ) -> Option<Reminder> {
        if self.paused() {
            return None;
        }
        let kind = NoticeKind::Reminder { timer };
        let previous = self.notices.iter().position(|n| n.kind == kind);
        (previous.is_some()
            || self
                .notices
                .iter()
                .filter(|n| matches!(n.kind, NoticeKind::Reminder { .. }))
                .count()
                < crate::MAX_SCHEDULED)
            .then_some(Reminder { timer, previous })
    }

    /// Duplicated asks race under the same lock and return the original id.
    pub(in crate::agents) fn leave(
        &mut self,
        at: i64,
        text: MessageText,
        kind: NoticeKind,
    ) -> NoticeId {
        if kind.asks()
            && let Some(existing) =
                self.notices.iter().find(|n| match (&kind, &n.kind) {
                    (
                        NoticeKind::Repository { request },
                        NoticeKind::Repository { request: pending },
                    ) => request == pending,
                    (NoticeKind::Repository { .. }, _)
                    | (_, NoticeKind::Repository { .. }) => false,
                    _ => n.asks() && n.text == text,
                })
        {
            return existing.id;
        }
        let id = NoticeId::allocate();
        if !kind.asks() {
            self.last = Some(Last {
                at,
                line: format!("said: {}", first_line(text.as_str())),
            });
        }
        if matches!(kind, NoticeKind::Note) {
            let mut notes = self
                .notices
                .iter()
                .enumerate()
                .filter(|(_, n)| matches!(n.kind, NoticeKind::Note))
                .rev();
            if let Some((oldest, _)) = notes.nth(NOTES - 1) {
                self.notices.remove(oldest);
            }
        }
        self.notices.push(Notice { id, at, text, kind });
        id
    }
}

impl Agents {
    /// Leaves the person `agent`'s note `text`. Its id.
    pub async fn notify(
        &self,
        agent: AgentId,
        text: &str,
    ) -> anyhow::Result<NoticeId> {
        self.leave(agent, text, NoticeKind::Note).await
    }

    /// Leaves the person `agent`'s question, with the answers it offers
    /// (none: any). Its id; the answer comes as an event.
    pub async fn ask(
        &self,
        agent: AgentId,
        question: &str,
        choices: Vec<String>,
    ) -> anyhow::Result<NoticeId> {
        self.leave(
            agent,
            question,
            NoticeKind::question(choices).map_err(anyhow::Error::msg)?,
        )
        .await
    }

    /// What `agent` left that the person has not dealt with yet: its
    /// questions waiting for an answer, and its notes not dismissed,
    /// oldest first.
    pub async fn waiting(&self, agent: AgentId) -> anyhow::Result<Vec<Notice>> {
        self.0.store.read(agent, |kept| kept.notices.clone()).await
    }

    async fn leave(
        &self,
        agent: AgentId,
        text: &str,
        kind: NoticeKind,
    ) -> anyhow::Result<NoticeId> {
        let text = MessageText::try_from(text).map_err(anyhow::Error::msg)?;
        let at = self.0.clock.now();
        let id = self
            .0
            .store
            .update(agent, |kept| kept.leave(at, text, kind))
            .await?;
        self.0.env.refresh();
        Ok(id)
    }

    pub(crate) async fn request_repository(
        &self,
        agent: AgentId,
        request: RepositoryRequest,
    ) -> anyhow::Result<NoticeId> {
        let text = format!(
            "May I change {} and run commands there as you?",
            request.repo
        );
        self.leave(agent, &text, NoticeKind::Repository { request })
            .await
    }

    /// Resolve the stored target, never a repository supplied with an
    /// answer. A second client cannot race a denial against a slow clone.
    pub(super) async fn decide_repository(
        &self,
        agent: AgentId,
        notice: NoticeId,
        decision: RepositoryDecision,
    ) -> anyhow::Result<()> {
        let _claim =
            self.0.deciding.claim((agent, notice)).ok_or_else(|| {
                anyhow::anyhow!("Already handling this repository request")
            })?;
        let gone =
            || anyhow::anyhow!("This repository request is no longer waiting");
        let request = self
            .0
            .store
            .read(agent, |kept| {
                kept.notices.iter().find_map(|item| match &item.kind {
                    NoticeKind::Repository { request } if item.id == notice => {
                        Some(request.clone())
                    }
                    _ => None,
                })
            })
            .await?
            .ok_or_else(gone)?;
        let via = request.via;
        let chats = self.0.env.conversations().ok_or_else(|| {
            anyhow::anyhow!("Repository access is unavailable")
        })?;
        let answer = chats
            .review_repository(RepositoryReview {
                agent,
                notice,
                request,
                decision,
            })
            .await?;
        let data = serde_json::to_value(answer)?;
        let at = self.0.clock.now();
        self.0
            .store
            .transact(agent, |kept| {
                let index = kept
                    .notices
                    .iter()
                    .position(|n| n.id == notice)
                    .ok_or_else(gone)?;
                kept.notices.remove(index);
                kept.enqueue(Event {
                    trigger: "repository".into(),
                    kind: Kind::Answer(via),
                    id: notice.to_string(),
                    at,
                    data,
                });
                Ok(())
            })
            .await
    }

    /// The person answered `agent`'s question `notice`: it goes, and the
    /// agent hears the answer as an event.
    pub(super) async fn answer(
        &self,
        agent: AgentId,
        notice: NoticeId,
        answer: crate::MessageText,
    ) -> anyhow::Result<()> {
        let now = self.0.clock.now();
        self.0
            .store
            .transact(agent, |kept| {
                let asked = kept
                    .notices
                    .extract_if(.., |item| {
                        item.id == notice && item.kind.accepts(&answer)
                    })
                    .next()
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "No waiting question accepts that answer"
                        )
                    })?;
                kept.enqueue(Event {
                    trigger: "ask".into(),
                    kind: Kind::Answer(None),
                    id: asked.id.to_string(),
                    at: now,
                    data: json!({ "question": asked.text, "answer": answer }),
                });
                Ok(())
            })
            .await
    }

    /// The person read `agent`'s note `notice`: it goes. A question goes
    /// only with an answer.
    pub(super) async fn dismiss(
        &self,
        agent: AgentId,
        notice: NoticeId,
    ) -> anyhow::Result<()> {
        let gone = self
            .0
            .store
            .update(agent, |kept| {
                let before = kept.notices.len();
                kept.notices.retain(|left| left.id != notice || left.asks());
                kept.notices.len() < before
            })
            .await?;
        anyhow::ensure!(gone, "{agent} has no note {notice}");
        Ok(())
    }

    pub(super) fn peer(
        &self,
        from: AgentId,
        to: &str,
    ) -> Result<(AgentId, String), String> {
        let recipient = self.identity(to).map_err(|e| e.to_string())?;
        if recipient.id == from {
            return Err("That is you: keep what you would tell yourself \
                        in your notes or your memory"
                .into());
        }
        self.hearer(to)
    }

    /// An agent that takes messages, and the trigger that hears them.
    pub(super) fn hearer(&self, to: &str) -> Result<(AgentId, String), String> {
        let recipient = self.identity(to).map_err(|e| e.to_string())?.id;
        let trigger_name = match self.0.registry.live(recipient) {
            Some(live) => live
                .declared
                .triggers
                .iter()
                .find(|trigger| matches!(trigger.kind, Rule::Message))
                .ok_or_else(|| format!("{to} hears no messages: its package declares no message trigger"))?.name.clone(),
            None => "message".to_owned(),
        };
        Ok((recipient, trigger_name))
    }

    /// The sender and the lifetime of the chain are host-issued.
    pub async fn send(
        &self,
        actor: Actor,
        to: &str,
        text: &str,
    ) -> Result<(), String> {
        let from = actor.id;
        let hop = actor.forward()?;
        let text = text.trim();
        if text.is_empty() {
            return Err("Say something".into());
        }
        if text.chars().count() > MAX_MESSAGE {
            return Err(format!("Keep it under {MAX_MESSAGE} characters"));
        }
        let (recipient, trigger_name) = self.peer(from, to)?;
        let sender = self
            .0
            .roster
            .lookup(from)
            .ok_or_else(|| "unknown sender".to_owned())?;
        let now = self.0.clock.now();
        self.enqueue_seq(recipient, |seq| Event {
            trigger: trigger_name,
            kind: Kind::Message(hop),
            id: format!("msg:{from}:{now:x}-{seq:x}"),
            at: now,
            data: json!({"from":sender.name.as_str(), "sender":from, "text":text}),
        })
        .await
        .map_err(|e| format!("{e:#}"))?;
        self.0.env.refresh();
        Ok(())
    }

    /// An agent pressed a button whose app writes to another agent. The
    /// words are the app's, and the chain of messages goes on.
    pub(super) async fn app_writes(
        &self,
        app: &heiko_ui_plugin::agents::apps::AppId,
        hop: heiko_ui_plugin::agents::Hop,
        to: &str,
        text: &str,
    ) -> Result<(), String> {
        let (recipient, trigger) = self.hearer(to)?;
        let now = self.0.clock.now();
        self.enqueue_seq(recipient, |seq| Event {
            trigger,
            kind: Kind::Message(hop),
            id: format!("msg:{app}:{now:x}-{seq:x}"),
            at: now,
            data: json!({"from":format!("the app {app}"), "app":app, "text":text}),
        })
        .await
        .map_err(|e| format!("{e:#}"))?;
        self.0.env.refresh();
        Ok(())
    }
}

/// `text`'s first line, cut to a sidebar row's length.
fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(80) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_owned(),
    }
}
