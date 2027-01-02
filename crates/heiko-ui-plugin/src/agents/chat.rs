//! The chat of an app (ADR 0096). The person, the agents and the app
//! itself write in it, and every agent that answers reads the same words.

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

use super::{
    AgentId,
    apps::{AppId, Editor},
};

/// The chat as the interface shows it. Older messages stay on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppChat {
    pub app: AppId,
    /// Oldest first.
    pub messages: Vec<Message>,
    /// There are messages before the first one here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub earlier: bool,
    /// The last message the person has seen.
    #[serde(default)]
    pub seen: u64,
    /// Who answers now, then who answers after, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<ChatTurn>,
    /// Who answers a message that mentions nobody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<AgentId>,
    /// The sessions where the agents work on their answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<RunId>,
}

/// An agent that will answer. It has a session once it started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatTurn {
    pub agent: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Steps>,
}

/// Where an agent worked on its answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Steps {
    pub run: RunId,
    /// The event in `run` that the answer belongs to.
    pub event: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    /// Counts from 1 in each chat.
    pub number: u64,
    /// In seconds since the epoch.
    pub at: i64,
    /// `at` in the host's time, as the interface shows it.
    #[serde(default)]
    pub when: String,
    pub said: Said,
}

/// What one line of the chat is, with who wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case", deny_unknown_fields)]
pub enum Said {
    Person {
        text: String,
    },
    Agent {
        agent: AgentId,
        /// As it was called then. It can have another name now, or be gone.
        name: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<Steps>,
    },
    /// The app left a note.
    App {
        text: String,
    },
    /// The app has a new program.
    Changed {
        editor: Editor,
        /// The agent's name then. None when the person did it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        how: Edit,
    },
    /// heiko says why an answer did not come.
    Heiko {
        text: String,
    },
}

impl Message {
    pub fn text(&mut self) -> Option<&mut String> {
        match &mut self.said {
            Said::Person { text }
            | Said::Agent { text, .. }
            | Said::App { text }
            | Said::Heiko { text } => Some(text),
            Said::Changed { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edit {
    /// The first version.
    Made,
    Changed,
    /// The previous version came back.
    Undone,
}

impl AppChat {
    /// What the agents and the app wrote since the person last looked.
    pub fn unseen(&self) -> impl Iterator<Item = &Message> {
        self.messages.iter().filter(|message| {
            message.number > self.seen
                && !matches!(
                    message.said,
                    Said::Person { .. } | Said::Changed { .. }
                )
        })
    }

    pub fn last(&self) -> u64 {
        self.messages.last().map_or(0, |message| message.number)
    }
}

/// The names `text` mentions, in order and once each. Code is not read:
/// `@media` in a stylesheet calls nobody.
pub fn mentions(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (index, block) in text.split("```").enumerate() {
        // What stands between two fences is code.
        if index % 2 == 1 {
            continue;
        }
        for line in block.lines() {
            // An odd backtick at the end of a line opens nothing.
            let parts: Vec<_> = line.split('`').collect();
            let closed = parts.len() % 2 == 1;
            for (index, part) in parts.iter().enumerate() {
                let last = index + 1 == parts.len();
                if index % 2 == 1 && (closed || !last) {
                    continue;
                }
                read_mentions(part, &mut names);
            }
        }
    }
    names
}

fn read_mentions(text: &str, names: &mut Vec<String>) {
    let mut before = None;
    for (at, letter) in text.char_indices() {
        let starts = letter == '@'
            && !before.is_some_and(|c: char| {
                c.is_alphanumeric() || matches!(c, '@' | '/' | '.' | '_' | '-')
            });
        before = Some(letter);
        if !starts {
            continue;
        }
        let rest = &text[at + 1..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(rest.len());
        let name = rest[..end].trim_end_matches('-').to_ascii_lowercase();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_is_a_name_after_an_at_outside_code() {
        for (text, named) in [
            ("@ceo please", vec!["ceo"]),
            ("Hi @ceo, and @front-end.", vec!["ceo", "front-end"]),
            ("@ceo then @CEO", vec!["ceo"]),
            ("(@ceo)", vec!["ceo"]),
            ("write to me@ceo.dev", vec![]),
            ("npm @scope/pkg", vec!["scope"]),
            ("`@media` and @ceo", vec!["ceo"]),
            ("```css\n@media print {}\n```\n@ceo look", vec!["ceo"]),
            ("a lone ` and @ceo", vec!["ceo"]),
            ("@ nobody, @- neither", vec![]),
            ("@frontend- done", vec!["frontend"]),
        ] {
            assert_eq!(mentions(text), named, "{text}");
        }
    }
}
