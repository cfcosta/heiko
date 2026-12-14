//! The Agents page, as a view tree (ADR 0045) in the frame the
//! interface gives a page.

use heiko_ui_plugin::{
    ViewCx,
    tree::{ButtonSize, Kind, Node, State, Tone},
};
use serde_json::{Value, json};

use super::{
    AgentsUi,
    GO,
    KEYS,
    NEW,
    OPEN,
    SECTION,
    WAKES,
    act_button,
    allowance,
    allowance_bars,
    allowance_share,
    events,
    gap,
    small,
    state_mark,
    told,
};
use crate::{Act, Agent, Overview, Status};

/// Every agent: those that need the person first, then a column each.
pub(super) fn overview(view: &mut ViewCx<'_, AgentsUi>) -> Node {
    if let Some(section) = section(view) {
        return section;
    }
    let overview = view.data.clone();
    // A column opens its agent's conversation: the chat it talks in, or
    // the first run the window knows in its repository.
    let runs: Vec<Option<String>> = overview
        .agents
        .iter()
        .map(|agent| {
            agent.chat.clone().or_else(|| {
                super::conversation_of(&agent.name, view)
                    .map(|run| run.0.to_string())
            })
        })
        .collect();
    let draft = |key: &str| {
        view.ui_value(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    overview_tree(&overview, &runs, view.compact, &draft)
}

/// The agent and the part of it the page is opened for, when its
/// parameters name both: an agent's sidebar rows send them.
fn asked<'a>(view: &ViewCx<'a, AgentsUi>) -> Option<(&'a Agent, &'a str)> {
    let agent = super::agent_of(view.params.get("project")?, view)?;
    let section = view.params.get(SECTION)?.as_str();
    matches!(section, WAKES | KEYS).then_some((agent, section))
}

/// The page's title: the agent's name when it shows one part of an
/// agent, else "Agents".
pub(super) fn title(view: &mut ViewCx<'_, AgentsUi>) -> String {
    match asked(view) {
        Some((agent, _)) => agent.name.clone(),
        None => "Agents".into(),
    }
}

/// The part of an agent the page is opened for, as the whole page.
fn section(view: &mut ViewCx<'_, AgentsUi>) -> Option<Node> {
    let (agent, section) = asked(view)?;
    section_tree(agent, section)
}

/// One part of `agent` as a page: its head, for the page's bar, names
/// the agent and the part and counts its rows, over what wakes it
/// ([`WAKES`]) or its keys ([`KEYS`]); nothing for another `section`.
pub fn section_tree(agent: &Agent, section: &str) -> Option<Node> {
    let (title, count, rows) = match section {
        WAKES => (
            "What wakes it",
            agent.triggers.len() + agent.scheduled.len(),
            super::run::wakes(agent, super::run::PAGE_ROOM),
        ),
        KEYS => ("Keys", agent.secrets.len(), super::run::secrets(agent)),
        _ => return None,
    };
    let mut page = vec![Node::Header {
        title: format!("{} / {title}", agent.name),
        meta: (count > 0)
            .then(|| Node::num(count.to_string()))
            .into_iter()
            .collect(),
        actions: vec![],
    }];
    page.extend(rows);
    Some(Node::Stack { children: page })
}

/// The Agents page's tree: `runs` are what each agent's column opens, in
/// the order of `overview`'s agents; question fields' drafts are read
/// with `draft`. On a phone (`compact`) the agents are one under the
/// other.
pub fn overview_tree(
    overview: &Overview,
    runs: &[Option<String>],
    compact: bool,
    draft: &dyn Fn(&str) -> Option<String>,
) -> Node {
    let waiting: Vec<&Agent> = overview
        .agents
        .iter()
        .filter(|agent| agent.needs_you())
        .collect();
    let waits: usize = waiting.iter().map(|agent| agent.waits_on_you()).sum();
    // The page's head, for its bar: how many agents there are, how many
    // things wait on the person, and the page's one block.
    let mut meta = Vec::new();
    if !overview.agents.is_empty() {
        meta.push(Node::num(heiko_ui_data::format::counted(
            overview.agents.len(),
            "agent",
        )));
    }
    if waits > 0 {
        meta.push(Node::Status {
            state: State::Ask,
            count: Some(u32::try_from(waits).unwrap_or(u32::MAX)),
            label: Some(match waits {
                1 => "1 needs you".to_owned(),
                n => format!("{n} need you"),
            }),
        });
    }
    let mut page = vec![Node::Header {
        title: "Agents".into(),
        meta,
        actions: vec![Node::primary_button(
            "New agent",
            ButtonSize::default(),
            GO,
            json!({ "page": NEW }),
        )],
    }];
    if !waiting.is_empty() {
        page.extend(needs_you(&waiting, waits, compact, draft));
        page.push(gap());
        page.push(Node::heading("Every agent"));
    }
    if overview.agents.is_empty() {
        page.push(Node::Empty {
            text: "No agents yet.".into(),
        });
        return Node::Stack { children: page };
    }
    let columns: Vec<[Node; 2]> = overview
        .agents
        .iter()
        .enumerate()
        .map(|(at, agent)| agent_column(agent, runs.get(at).cloned().flatten()))
        .collect();
    if compact {
        page.extend(Node::ruled(
            columns
                .into_iter()
                .map(|[top, foot]| Node::stack([top, foot])),
        ));
    } else {
        // A row each: the agent, what it is for, what wakes it, what it
        // did last, the day's allowance, and the way to its chat.
        page.push(Node::Table {
            head: ["Agent", "What it does", "Wakes on", "Last", "Today", ""]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            rows: overview
                .agents
                .iter()
                .enumerate()
                .map(|(at, agent)| {
                    agent_cells(agent, runs.get(at).cloned().flatten())
                })
                .collect(),
            widths: AGENT_CELLS.to_vec(),
        });
    }
    Node::Stack { children: page }
}

/// The shares of the width a "Needs you" row gives the agent, when, what
/// it says, and what the person can do.
const NEEDS_YOU: [f32; 4] = [1.6, 1., 6., 2.4];

/// The agents that wait on the person under their section's head, which
/// counts the `waits`: a ruled row for each thing, each answerable in
/// place, with one primary action and the rest quiet. On a phone
/// (`compact`) a row is its parts one under the other.
fn needs_you(
    agents: &[&Agent],
    waits: usize,
    compact: bool,
    draft: &dyn Fn(&str) -> Option<String>,
) -> Vec<Node> {
    let name = |agent: &Agent| Node::rich(format!("**{}**", agent.name));
    // An agent's own state, when that is what waits: what to say of
    // it, after its icon, and what the person can do.
    let own = |agent: &Agent| match &agent.status {
        Status::AtCap => Some((
            format!(
                "Reached today's allowance; {} waiting.",
                events(agent.queued),
            ),
            Some(small(act_button(
                super::ALLOW_MORE,
                Kind::Primary,
                &Act::AllowMore {
                    agent: agent.name.clone(),
                },
            ))),
        )),
        Status::Broken { error } => {
            Some((format!("Nothing wakes it: {error}"), None))
        }
        _ => None,
    };
    let head = Node::Header {
        title: "Needs you".into(),
        meta: vec![Node::Badge {
            text: waits.to_string(),
            hot: true,
        }],
        actions: vec![],
    };
    if compact {
        let mut rows = Vec::new();
        for agent in agents {
            if let Some((text, action)) = own(agent) {
                let mut row = vec![
                    state_mark(&agent.status),
                    name(agent),
                    Node::text(text),
                    Node::Spacer,
                ];
                row.extend(action);
                rows.push(Node::Row { children: row });
            }
            // What it left for the person: its notes and questions.
            rows.extend(super::notices::rows(agent, true, draft));
        }
        let mut section = vec![head];
        section.extend(Node::ruled(rows));
        return section;
    }
    let mut rows = Vec::new();
    for agent in agents {
        if let Some((text, action)) = own(agent) {
            let mut end = vec![Node::Spacer];
            end.extend(action);
            rows.push(vec![
                Node::row([state_mark(&agent.status), name(agent)]),
                Node::Stack { children: vec![] },
                Node::text(text),
                Node::Row { children: end },
            ]);
        }
        rows.extend(super::notices::lines(agent, draft));
    }
    vec![
        head,
        Node::Table {
            head: vec![],
            rows,
            widths: NEEDS_YOU.to_vec(),
        },
    ]
}

/// The shares of the width the table of agents gives each cell.
const AGENT_CELLS: [f32; 6] = [1.3, 2.2, 1.8, 1.6, 1., 0.5];

/// One agent as a row of the table: where it stands, as an icon, and its
/// name with what is counted or timed of it; what it is for; what wakes
/// it, a line each; what it did last; the day's allowance; and the way
/// to its conversation, `run`.
fn agent_cells(agent: &Agent, run: Option<String>) -> Vec<Node> {
    let caption = match (&agent.status, agent.next()) {
        (Status::Working, _) => vec![Node::num(events(agent.queued))],
        (Status::Waiting, Some(next)) => vec![Node::Due {
            id: format!("agent-{}-next", agent.name),
            at: next * 1000,
        }],
        (Status::Paused | Status::AtCap, _) => {
            vec![Node::num(format!("{} waiting", events(agent.queued)))]
        }
        (Status::Waiting, None) | (Status::Broken { .. }, _) => vec![],
    };
    // Lines that never wrap: what does not fit is cut at the cell's
    // edge, so no cell takes another's room.
    let mut name = vec![Node::Line {
        children: vec![
            state_mark(&agent.status),
            Node::rich(format!("**{}**", agent.name)),
        ],
    }];
    if !caption.is_empty() {
        name.push(Node::Line { children: caption });
    }
    let mut does = vec![Node::quiet(agent.purpose.clone())];
    if let Some(problem) = &agent.sandbox {
        does.push(told(State::Flagged, problem));
    }
    let wakes = agent
        .triggers
        .iter()
        .map(|trigger| Node::Line {
            children: vec![
                Node::toned_mono(
                    trigger.kind_label(),
                    if trigger.error.is_some() {
                        Tone::Bad
                    } else {
                        Tone::Info
                    },
                ),
                Node::mono(trigger.label()),
            ],
        })
        .collect();
    let last = match &agent.last {
        Some(last) => Node::stack([
            Node::text(last.line.clone()),
            Node::Ago {
                id: format!("agent-{}-last", agent.name),
                at: last.at * 1000,
            },
        ]),
        None => Node::quiet("Nothing yet"),
    };
    let today =
        Node::stack([Node::num(allowance_share(agent)), allowance_bars(agent)]);
    let open = match run {
        Some(run) => Node::ghost_button(
            "Open",
            ButtonSize::Small,
            OPEN,
            json!({ "run": run }),
        ),
        None => Node::Stack { children: vec![] },
    };
    vec![
        Node::Stack { children: name },
        Node::Stack { children: does },
        Node::Stack { children: wakes },
        last,
        today,
        open,
    ]
}

/// One agent, in two parts: where it stands, as an icon, and its name,
/// what waits for it or when it wakes next, what it is for and what
/// wakes it; then what it did last and how much of the day's allowance
/// it used. `run` is the conversation it opens.
fn agent_column(agent: &Agent, run: Option<String>) -> [Node; 2] {
    // The icon says where it stands: beside it, only what is counted or
    // timed.
    let waiting = || Node::num(format!("{} waiting", events(agent.queued)));
    let caption = match (&agent.status, agent.next()) {
        (Status::Working, _) => vec![Node::num(events(agent.queued))],
        (Status::Waiting, Some(next)) => vec![
            Node::quiet("next"),
            Node::Due {
                id: format!("agent-{}-next", agent.name),
                at: next * 1000,
            },
        ],
        (Status::Paused | Status::AtCap, _) => vec![waiting()],
        (Status::Waiting, None) | (Status::Broken { .. }, _) => vec![],
    };
    let mut head = vec![
        state_mark(&agent.status),
        Node::rich(format!("**{}**", agent.name)),
    ];
    head.extend(caption);
    head.push(Node::Spacer);
    if let Some(run) = run {
        head.push(Node::ghost_button(
            "Open",
            ButtonSize::Small,
            OPEN,
            json!({ "run": run }),
        ));
    }
    let mut column = vec![
        Node::Row { children: head },
        Node::text(agent.purpose.clone()),
    ];
    if let Some(problem) = &agent.sandbox {
        column.push(told(State::Flagged, problem));
    }
    // What wakes it, a ruled row each: its kind, what, and when next. A
    // poll that fails shows as bad; its panel says why.
    for trigger in &agent.triggers {
        column.push(Node::Rule);
        let mut row = vec![
            Node::toned_mono(
                trigger.kind_label(),
                if trigger.error.is_some() {
                    Tone::Bad
                } else {
                    Tone::Info
                },
            ),
            Node::mono(trigger.label()),
            Node::Spacer,
        ];
        if let Some(next) = trigger.next {
            row.push(Node::Due {
                id: format!("agent-{}-{}-next", agent.name, trigger.name),
                at: next * 1000,
            });
        }
        column.push(Node::Row { children: row });
    }
    let mut foot = vec![match &agent.last {
        Some(last) => Node::row([
            Node::quiet(format!("{} ·", last.line)),
            Node::Ago {
                id: format!("agent-{}-last", agent.name),
                at: last.at * 1000,
            },
        ]),
        None => Node::quiet("nothing yet"),
    }];
    foot.extend(allowance(agent));
    [
        Node::Stack { children: column },
        Node::Stack { children: foot },
    ]
}
