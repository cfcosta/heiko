//! What an agent says to the person and to other agents (ADR 0037): its
//! notes and questions, the person's answers, which it hears as events,
//! and its messages to other agents.

use std::path::Path;

use heiko_ui_plugin::{agent_policy::HopCheck, agents::Directory};
use serde_json::{Value, json};

use super::{AgentId, Agents};
use crate::{
    Last,
    Notice,
    TriggerKind,
    event::{Event, Kind},
};

/// The most notes an agent keeps for the person: an older one goes when
/// a new one comes. Questions stay until answered.
const NOTES: usize = 20;

/// The longest note, question or choice, in characters: the person
/// reads them.
pub const MAX_TEXT: usize = 4000;

/// The longest message to another agent, in characters. One over its
/// message's inline data reaches it as an artifact (ADR 0037).
pub const MAX_MESSAGE: usize = 1_000_000;

/// How far a message may go, agent to agent, through turns that only
/// messages woke (ADR 0037's guard against ping-pong).
pub const MAX_HOPS: u64 = 8;

impl crate::state::Kept {
    /// Duplicated asks race under the same lock and return the original id.
    pub(super) fn leave(
        &mut self,
        at: i64,
        text: &str,
        choices: Option<Vec<String>>,
    ) -> anyhow::Result<String> {
        if choices.is_some()
            && let Some(existing) =
                self.notices.iter().find(|n| n.asks() && n.text == text)
        {
            return Ok(existing.id.clone());
        }
        self.noticed = self
            .noticed
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Notice ids exhausted"))?;
        let id = format!("n{}", self.noticed);
        if choices.is_none() {
            self.last = Some(Last {
                at,
                line: format!("said: {}", first_line(text)),
            });
            let mut notes = self
                .notices
                .iter()
                .enumerate()
                .filter(|(_, n)| !n.asks())
                .rev();
            if let Some((oldest, _)) = notes.nth(NOTES - 1) {
                self.notices.remove(oldest);
            }
        }
        self.notices.push(Notice {
            id: id.clone(),
            at,
            text: text.to_owned(),
            choices,
        });
        Ok(id)
    }
}

impl Agents {
    /// The agent whose repository is checked out at `checkout`, if it is
    /// one's.
    pub fn agent_at(&self, checkout: &Path) -> Option<AgentId> {
        if checkout.parent() != Some(self.0.root.as_path()) {
            return None;
        }
        let id = AgentId::try_from(checkout.file_name()?.to_str()?.to_owned())
            .ok()?;
        self.0.roster.lookup(id).map(|i| i.id)
    }

    /// Leaves the person `agent`'s note `text`. Its id.
    pub async fn notify(
        &self,
        agent: AgentId,
        text: &str,
    ) -> anyhow::Result<String> {
        self.leave(agent, text, None).await
    }

    /// Leaves the person `agent`'s question, with the answers it offers
    /// (none: any). Its id; the answer comes as an event.
    pub async fn ask(
        &self,
        agent: AgentId,
        question: &str,
        choices: Vec<String>,
    ) -> anyhow::Result<String> {
        for choice in &choices {
            anyhow::ensure!(!choice.trim().is_empty(), "A choice is empty");
            anyhow::ensure!(
                choice.chars().count() <= MAX_TEXT,
                "A choice is longer than {MAX_TEXT} characters"
            );
        }
        self.leave(agent, question, Some(choices)).await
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
        choices: Option<Vec<String>>,
    ) -> anyhow::Result<String> {
        let text = text.trim();
        anyhow::ensure!(!text.is_empty(), "Say something");
        anyhow::ensure!(
            text.chars().count() <= MAX_TEXT,
            "Keep it under {MAX_TEXT} characters"
        );
        let at = self.0.clock.now();
        let id = self
            .0
            .store
            .transact(agent, |kept| kept.leave(at, text, choices))
            .await?;
        self.0.env.refresh();
        Ok(id)
    }

    /// The person answered `agent`'s question `notice`: it goes, and the
    /// agent hears the answer as an event.
    pub(super) async fn answer(
        &self,
        agent: AgentId,
        notice: &str,
        answer: &str,
    ) -> anyhow::Result<()> {
        let answer = answer.trim();
        anyhow::ensure!(!answer.is_empty(), "Write an answer");
        let now = self.0.clock.now();
        self.0
            .store
            .transact(agent, |kept| {
                let at = kept
                    .notices
                    .iter()
                    .position(|left| left.id == notice && left.asks())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "{agent} has no question {notice} waiting"
                        )
                    })?;
                let asked = kept.notices.remove(at);
                kept.enqueue(Event {
                    trigger: "ask".into(),
                    kind: Kind::Answer,
                    id: asked.id,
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
        notice: &str,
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

    /// How many hops a message goes when sent in a turn that heard `input`,
    /// delegated to `heiko.agent-policy` (ADR 0070).
    pub async fn hops_of(&self, input: &str) -> Result<HopCheck, String> {
        self.policy()?.hops_of(input).await
    }

    /// Puts `from`'s message `text` in `to`'s queue, `hops` from the
    /// first message of its chain ([`Self::hops_of`]). It is refused, with
    /// why, past the active policy's hop limit, to an agent that hears no
    /// messages, and to the sender itself.
    pub async fn send(
        &self,
        from: AgentId,
        to: &str,
        text: &str,
        hops: u64,
    ) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Say something".into());
        }
        if text.chars().count() > MAX_MESSAGE {
            return Err(format!("Keep it under {MAX_MESSAGE} characters"));
        }
        let recipient = self.identity(to).map_err(|e| e.to_string())?;
        if recipient.id == from {
            return Err("That is you: keep what you would tell yourself \
                        in your notes or your memory"
                .into());
        }
        let max_hops = self.policy()?.hops_of("").await?.max_hops;
        if hops > max_hops {
            return Err(format!(
                "Not sent: it would be the {hops}th message in a row \
                 between agents with nothing else waking them, and heiko \
                 stops at {max_hops}. Do what is left yourself, or \
                 notify the person."
            ));
        }
        let sender = self
            .0
            .roster
            .lookup(from)
            .ok_or_else(|| "unknown sender".to_owned())?;
        let trigger_name=match self.0.registry.live(recipient.id){
            Some(live)=>live.declared.triggers.into_iter().find(|trigger|matches!(trigger.kind,TriggerKind::Message)).map(|trigger|trigger.name).ok_or_else(||format!("{to} hears no messages: its package declares no message trigger"))?,
            None=>"message".to_owned(),
        };
        let now = self.0.clock.now();
        self.enqueue_seq(recipient.id, |seq| Event {
            trigger: trigger_name,
            kind: Kind::Message,
            id: format!("msg:{from}:{now:x}-{seq:x}"),
            at: now,
            data: message_data(sender.name.as_str(), text, hops),
        })
        .await
        .map_err(|e| format!("{e:#}"))?;
        self.0.env.refresh();
        Ok(())
    }
}

/// The data of `from`'s message `text`, `hops` from the first of its
/// chain: its hops ahead of its text, so a message cut short, or kept as
/// an artifact with only its head, still says how far it went.
pub fn message_data(from: &str, text: &str, hops: u64) -> Value {
    json!({ "from": from, "hops": hops, "text": text })
}

/// `text`'s first line, cut to a sidebar row's length.
fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(80) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_owned(),
    }
}
