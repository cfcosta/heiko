//! What wakes an agent and the keys it needs, as view tree rows
//! (ADR 0045) for the Agents page sections.

use heiko_ui_plugin::tree::{Kind, Node, State, Tone};

use super::{
    SAVE_SECRET,
    SECRET_NAME_INPUT,
    SECRET_VALUE_INPUT,
    act_button,
    small,
};
use crate::{Act, Agent};

/// How many characters wide the kind of a thing that wakes the agent
/// is set: the longest, `schedule`.
const KIND_WIDTH: usize = 8;

/// How many characters of what wakes it a row on a page of its own has
/// room for, beside its kind and when.
pub(super) const PAGE_ROOM: usize = 96;

/// How many of those characters a row's "drop" takes.
const DROP_ROOM: usize = 6;

/// The kind at the head of a row of what wakes the agent: on one line,
/// filled to [`KIND_WIDTH`] so every row's text starts in one column.
fn wake_kind(label: &str) -> Node {
    Node::Pill {
        text: format!("{label:\u{a0}<width$}", width = KIND_WIDTH),
        mono: true,
    }
}

/// `text`, cut to `room` characters, the last a mark that it goes on.
fn clipped(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(room.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// One thing that wakes the agent: a line of its kind, what it is, cut
/// to `room` characters, and `end` at the right; then `under`, each a
/// line of its own.
fn wake(
    kind: Node,
    what: &str,
    room: usize,
    end: Vec<Node>,
    under: Vec<Node>,
) -> Node {
    let mut row = vec![
        kind,
        // One line, in mono: it never breaks inside a word.
        Node::Marked {
            text: clipped(what, room),
            spans: vec![],
        },
        Node::Spacer,
    ];
    row.extend(end);
    let mut lines = vec![Node::Row { children: row }];
    lines.extend(under);
    Node::Stack { children: lines }
}

/// What wakes `agent`, a ruled row each: its triggers, then what it
/// scheduled for itself. `room` is how many characters of what each is
/// a row shows.
pub(super) fn wakes(agent: &Agent, room: usize) -> Vec<Node> {
    let mut rows: Vec<Node> = agent
        .triggers
        .iter()
        .map(|trigger| {
            // A stream says whether it is open, as an icon; the rest,
            // when they fire next or fired last.
            let when = match (trigger.connection(), trigger.next, trigger.last)
            {
                (Some(connection), ..) => Some(Node::status(
                    if trigger.live == Some(true) {
                        State::Met
                    } else {
                        State::Idle
                    },
                    connection,
                )),
                (None, Some(next), _) => Some(Node::Due {
                    id: format!("trigger-{}-{}-next", agent.name, trigger.name),
                    at: next * 1000,
                }),
                (None, None, Some(last)) => Some(Node::Ago {
                    id: format!("trigger-{}-{}-last", agent.name, trigger.name),
                    at: last * 1000,
                }),
                (None, None, None) => None,
            };
            // A poll or a stream that failed has the stopped icon, and
            // says why under it.
            let error = trigger
                .error
                .as_ref()
                .map(|error| Node::toned_mono(error.clone(), Tone::Bad));
            let failing = error
                .as_ref()
                .map(|_| Node::status(State::Stopped, "failing"));
            wake(
                wake_kind(trigger.kind_label()),
                &trigger.label(),
                room,
                failing.into_iter().chain(when).collect(),
                error.into_iter().collect(),
            )
        })
        .collect();
    rows.extend(scheduled(agent, room));
    if rows.is_empty() {
        return vec![Node::Empty {
            text: "Nothing yet.".into(),
        }];
    }
    Node::ruled(rows)
}

/// What `agent` scheduled for itself, soonest first, a row each:
/// whether it repeats, its name, and when, with a way for the person to
/// drop it; under it, when it repeats and the note it left itself.
fn scheduled(agent: &Agent, room: usize) -> Vec<Node> {
    agent
        .scheduled
        .iter()
        .map(|scheduled| {
            let repeats = !matches!(scheduled.when, crate::When::Once { .. });
            let note = match (repeats, scheduled.note.is_empty()) {
                (true, true) => scheduled.when.label(),
                (true, false) => {
                    format!("{} · {}", scheduled.when.label(), scheduled.note)
                }
                (false, _) => scheduled.note.clone(),
            };
            let under = (!note.is_empty()).then(|| Node::quiet(note));
            wake(
                wake_kind(if repeats { "repeats" } else { "once" }),
                &scheduled.name,
                room.saturating_sub(DROP_ROOM),
                vec![
                    Node::Due {
                        id: format!(
                            "scheduled-{}-{}",
                            agent.name, scheduled.name
                        ),
                        at: scheduled.next * 1000,
                    },
                    small(act_button(
                        "Drop",
                        Kind::Ghost,
                        &Act::Unschedule {
                            agent: agent.name.clone(),
                            name: scheduled.name.clone(),
                        },
                    )),
                ],
                under.into_iter().collect(),
            )
        })
        .collect()
}

/// The secrets `agent` names, a ruled row each, with the icon of
/// whether the store has it and a way to remove one it has, and a way
/// to save one: heiko's secret store holds the values, which never come
/// back here.
pub(super) fn secrets(agent: &Agent) -> Vec<Node> {
    let mut rows: Vec<Node> = Node::ruled(agent.secrets.iter().map(|secret| {
        let mut row = vec![
            if secret.set {
                Node::status(State::Met, "set")
            } else {
                Node::status(State::Ask, "missing")
            },
            Node::mono(secret.name.clone()),
        ];
        if secret.set {
            row.push(Node::Spacer);
            row.push(small(act_button(
                "Remove",
                Kind::Ghost,
                &Act::RemoveSecret {
                    agent: agent.name.clone(),
                    name: secret.name.clone(),
                },
            )));
        }
        Node::Row { children: row }
    }));
    if agent.secrets.is_empty() {
        rows.push(Node::Empty {
            text: "No keys needed yet.".into(),
        });
    }
    rows.push(Node::Input {
        id: SECRET_NAME_INPUT.into(),
        placeholder: Some("github".into()),
        multiline: false,
        submit: None,
        keep: true,
        secret: false,
        local: false,
        focus: None,
    });
    // Drawn as dots, kept out of the shared UI state; Enter saves it.
    rows.push(Node::Input {
        id: SECRET_VALUE_INPUT.into(),
        placeholder: Some("its value, then Enter".into()),
        multiline: false,
        submit: Some(format!("{SAVE_SECRET}:{}", agent.name)),
        keep: false,
        secret: true,
        local: false,
        focus: None,
    });
    rows
}
