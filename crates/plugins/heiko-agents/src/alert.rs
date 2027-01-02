//! What reaches the person about their agents when they are not looking
//! (ADR 0037): a note or a question an agent left, and an agent that
//! reached its day's allowance. The desktop shows these as notifications, and so does
//! the paired phone; heiko-ui-plugin's `Watch` decides when, for both.

use heiko_ui_plugin::{
    Link,
    WaitGroup,
    WaitItem,
    Waiting,
    agents::{
        apps::App,
        chat::{AppChat, Said},
    },
};

use crate::{Agent, Overview, Status};

/// What waits on the person among the agents: each one's notes and
/// questions, and its spent day, as [`heiko_ui_plugin::points::WAITING`]
/// lists them.
pub fn waiting(overview: &Overview) -> Waiting {
    let agents = overview.agents.iter().map(|agent| WaitGroup {
        to: Link::page(crate::ui::OVERVIEW)
            .param("agent", agent.id.to_string()),
        items: items(agent),
        away: away(agent),
    });
    let apps = overview.chats.iter().filter_map(|chat| {
        let app = overview.app(&chat.app)?;
        let items = written(app, chat);
        Some(WaitGroup {
            to: crate::ui::app_link(app),
            away: written_away(app, &items),
            items,
        })
    });
    Waiting {
        groups: agents.chain(apps).collect(),
    }
}

/// What the agents and the app wrote in its chat, until the person looks.
fn written(app: &App, chat: &AppChat) -> Vec<WaitItem> {
    let app = app.view.title();
    chat.unseen()
        .filter_map(|message| {
            let (title, text) = match &message.said {
                Said::Agent { name, text, .. } => {
                    (format!("{name} in {app}"), text)
                }
                Said::App { text } => (format!("{app} says"), text),
                Said::Heiko { text } => (app.to_owned(), text),
                Said::Person { .. } | Said::Changed { .. } => return None,
            };
            Some(WaitItem {
                id: message.number.to_string(),
                title,
                body: text.clone(),
            })
        })
        .collect()
}

fn written_away(app: &App, items: &[WaitItem]) -> Option<WaitItem> {
    let last = items.last()?;
    Some(WaitItem {
        id: last.id.clone(),
        title: app.view.title().to_owned(),
        body: match items.len() {
            1 => "While you were away: 1 new message".to_owned(),
            count => format!("While you were away: {count} new messages"),
        },
    })
}

/// Each thing of `agent`'s that waits on the person: its notes and
/// questions by their ids, then its cap while it is spent.
fn items(agent: &Agent) -> Vec<WaitItem> {
    let mut items: Vec<WaitItem> = agent
        .notices
        .iter()
        .map(|notice| WaitItem {
            id: notice.id.to_string(),
            title: if notice.asks() {
                format!("{} asks you", agent.name)
            } else {
                format!("{} says", agent.name)
            },
            body: notice.text.as_str().to_owned(),
        })
        .collect();
    if agent.status == Status::AtCap {
        items.push(WaitItem {
            id: AT_CAP.into(),
            title: format!("{} reached its cap", agent.name),
            body: "It reached today's allowance; its events wait for tomorrow \
                   or for you"
                .into(),
        });
    }
    items
}

/// The id of an agent's spent day among what waits.
const AT_CAP: &str = "at-cap";

/// One notice for all `agent` has waiting, when first seen: its
/// questions, its notes, its cap.
fn away(agent: &Agent) -> Option<WaitItem> {
    let questions = agent.notices.iter().filter(|notice| notice.asks()).count();
    let notes = agent.notices.len() - questions;
    let at_cap = agent.status == Status::AtCap;
    let count = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    let mut parts: Vec<String> = [
        count(questions, "question", "questions"),
        count(notes, "note", "notes"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if at_cap {
        parts.push("it reached today's allowance".to_owned());
    }
    if parts.is_empty() {
        return None;
    }
    Some(WaitItem {
        // A summary opens one actual waiting item. Its text may outlive
        // that item on the lock screen, so a stale tap must be harmless.
        id: agent
            .notices
            .last()
            .map_or_else(|| AT_CAP.into(), |note| note.id.to_string()),
        title: format!("{} needs you", agent.name),
        body: format!("While you were away: {}", parts.join(", ")),
    })
}
