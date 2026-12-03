//! What an agent left for the person (ADR 0037): each note, with a way
//! to dismiss it, and each question, with a way to answer it. Its panel
//! draws them as rows of a narrow column, the Agents page as a table's.

use heiko_ui_plugin::tree::{ButtonSize, Kind, Node, State, draft_key};
use serde_json::json;

use super::{ANSWER, act_button, answer_input, small, status};
use crate::{Act, Agent, Notice};

/// One notice, in the parts a row is laid out from.
struct Left {
    mark: Node,
    /// How long ago it was left.
    when: Vec<Node>,
    text: Node,
    /// What the person can do with it, the one that matters first.
    actions: Vec<Node>,
    /// The field of a question that takes any answer.
    field: Option<Node>,
    /// Whether it is a note: its only action dismisses it.
    note: bool,
}

/// `agent`'s notices, oldest first, in parts.
fn left(agent: &Agent, draft: &dyn Fn(&str) -> Option<String>) -> Vec<Left> {
    agent
        .notices
        .iter()
        .map(|notice| {
            let (actions, field) = actions(agent, notice, draft);
            Left {
                // Its icon says whether it asks or only says.
                mark: if notice.asks() {
                    status(State::Ask, "asks")
                } else {
                    status(State::Idle, "says")
                },
                when: vec![Node::Ago {
                    id: format!("notice-{}-{}", agent.name, notice.id),
                    at: notice.at * 1000,
                }],
                text: Node::text(&*notice.text),
                actions,
                field,
                note: notice.choices.is_none(),
            }
        })
        .collect()
}

/// A row for each of `agent`'s notices, oldest first, for a narrow
/// column: the icon of whether it asks or says, the agent's name when
/// `named`, how long ago, then what it says, and under that what the
/// person can do with it. A note's "Dismiss" is at its head's end. A
/// question with choices answers with one click, the first of them the
/// row's primary action; one without takes its own field, whose draft
/// `draft` gives by the field's UI state key.
pub fn rows(
    agent: &Agent,
    named: bool,
    draft: &dyn Fn(&str) -> Option<String>,
) -> Vec<Node> {
    left(agent, draft)
        .into_iter()
        .map(|left| {
            let mut head = vec![left.mark];
            if named {
                head.push(Node::Rich {
                    text: format!("**{}**", agent.name),
                });
            }
            head.extend(left.when);
            // A note's way out is at its head's end; a question's
            // choices go under what it asks.
            let under = if left.note {
                head.push(Node::Spacer);
                head.extend(left.actions);
                Vec::new()
            } else {
                left.actions
            };
            let mut row = vec![Node::Row { children: head }, left.text];
            if !under.is_empty() {
                row.push(Node::Row { children: under });
            }
            row.extend(left.field);
            Node::Stack { children: row }
        })
        .collect()
}

/// A table row for each of `agent`'s notices, oldest first, for the
/// Agents page: the icon of whether it asks or says and the agent, how
/// long ago, what it says over its field, and what the person can do
/// with it at the row's end.
pub fn lines(
    agent: &Agent,
    draft: &dyn Fn(&str) -> Option<String>,
) -> Vec<Vec<Node>> {
    left(agent, draft)
        .into_iter()
        .map(|left| {
            let mut said = vec![left.text];
            said.extend(left.field);
            let mut end = vec![Node::Spacer];
            end.extend(left.actions);
            vec![
                Node::row([
                    left.mark,
                    Node::Rich {
                        text: format!("**{}**", agent.name),
                    },
                ]),
                Node::Row {
                    children: left.when,
                },
                Node::Stack { children: said },
                Node::Row { children: end },
            ]
        })
        .collect()
}

/// What the person can do with `notice`: its actions, the first of a
/// question's choices the primary one and the rest plain, and the field for
/// a question that takes any answer, with its primary "Answer".
fn actions(
    agent: &Agent,
    notice: &Notice,
    draft: &dyn Fn(&str) -> Option<String>,
) -> (Vec<Node>, Option<Node>) {
    let (name, key) = (agent.name.clone(), notice.id.clone());
    match &notice.choices {
        None => (
            vec![small(act_button(
                "Dismiss",
                Kind::Ghost,
                &Act::Dismiss {
                    agent: name,
                    notice: key,
                },
            ))],
            None,
        ),
        Some(choices) if !choices.is_empty() => (
            choices
                .iter()
                .enumerate()
                .map(|(n, choice)| {
                    small(act_button(
                        choice,
                        if n == 0 { Kind::Primary } else { Kind::Plain },
                        &Act::Answer {
                            agent: name.clone(),
                            notice: key.clone(),
                            answer: choice.clone(),
                        },
                    ))
                })
                .collect(),
            None,
        ),
        Some(_) => {
            let input = answer_input(&name, &key);
            let answer = draft(&draft_key(&input)).unwrap_or_default();
            let mut row = vec![Node::Input {
                id: input,
                placeholder: Some("Your answer".into()),
                multiline: false,
                submit: Some(format!("{ANSWER}:{name}/{key}")),
                keep: false,
                secret: false,
                focus: None,
            }];
            if !answer.trim().is_empty() {
                row.push(Node::Button {
                    label: "Answer".into(),
                    action: ANSWER.into(),
                    args: json!({ "agent": name, "notice": key, "answer": answer }),
                    kind: Kind::Primary,
                    icon: None,
                    size: ButtonSize::Small,
                    wide: false,
                });
            }
            (Vec::new(), Some(Node::Row { children: row }))
        }
    }
}
