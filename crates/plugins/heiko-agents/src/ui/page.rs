//! The Agents page and the New agent form, each a view tree (ADR 0045)
//! in the frame the interface gives a page.

use heiko_ui_plugin::{
    ViewCx,
    tree::{Kind, Node, State, Tone},
};
use serde_json::{Value, json};

use super::{
    AgentsUi,
    CAP,
    Form,
    GO,
    KEYS,
    MCP,
    MODEL,
    NAME_INPUT,
    NEW,
    OPEN,
    OVERVIEW,
    PURPOSE_INPUT,
    SECTION,
    SERVERS,
    SET,
    START,
    WAKES,
    WINDOW,
    act_button,
    allowance,
    allowance_bars,
    allowance_share,
    button,
    events,
    gap,
    num,
    open,
    segments,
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
            .then(|| num(count.to_string()))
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
        meta.push(num(match overview.agents.len() {
            1 => "1 agent".to_owned(),
            n => format!("{n} agents"),
        }));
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
        actions: vec![button(
            "New agent",
            Kind::Primary,
            GO,
            json!({ "page": NEW }),
        )],
    }];
    if !waiting.is_empty() {
        page.extend(needs_you(&waiting, waits, compact, draft));
        page.push(gap());
        page.push(Node::Heading {
            text: "Every agent".into(),
        });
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
        page.extend(ruled(
            columns
                .into_iter()
                .map(|[top, foot]| Node::stack([top, foot]))
                .collect(),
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

/// `rows` with a hairline between each two.
pub(super) fn ruled(rows: Vec<Node>) -> Vec<Node> {
    let mut ruled = Vec::with_capacity(rows.len() * 2);
    for (at, row) in rows.into_iter().enumerate() {
        if at > 0 {
            ruled.push(Node::Rule);
        }
        ruled.push(row);
    }
    ruled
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
    let name = |agent: &Agent| Node::Rich {
        text: format!("**{}**", agent.name),
    };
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
        section.extend(ruled(rows));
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
        (Status::Working, _) => vec![num(events(agent.queued))],
        (Status::Waiting, Some(next)) => vec![Node::Due {
            id: format!("agent-{}-next", agent.name),
            at: next * 1000,
        }],
        (Status::Paused | Status::AtCap, _) => {
            vec![num(format!("{} waiting", events(agent.queued)))]
        }
        (Status::Waiting, None) | (Status::Broken { .. }, _) => vec![],
    };
    // Lines that never wrap: what does not fit is cut at the cell's
    // edge, so no cell takes another's room.
    let mut name = vec![Node::Line {
        children: vec![
            state_mark(&agent.status),
            Node::Rich {
                text: format!("**{}**", agent.name),
            },
        ],
    }];
    if !caption.is_empty() {
        name.push(Node::Line { children: caption });
    }
    let mut does = vec![Node::Toned {
        text: agent.purpose.clone(),
        tone: Tone::Neutral,
        mono: false,
    }];
    if let Some(problem) = &agent.sandbox {
        does.push(told(State::Flagged, problem));
    }
    let wakes = agent
        .triggers
        .iter()
        .map(|trigger| Node::Line {
            children: vec![
                Node::Toned {
                    text: trigger.kind_label().into(),
                    tone: if trigger.error.is_some() {
                        Tone::Bad
                    } else {
                        Tone::Info
                    },
                    mono: true,
                },
                Node::Mono {
                    text: trigger.label(),
                },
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
        None => Node::Toned {
            text: "Nothing yet".into(),
            tone: Tone::Neutral,
            mono: false,
        },
    };
    let today =
        Node::stack([num(allowance_share(agent)), allowance_bars(agent)]);
    let open = match run {
        Some(run) => {
            small(button("Open", Kind::Ghost, OPEN, json!({ "run": run })))
        }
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
    let waiting = || num(format!("{} waiting", events(agent.queued)));
    let caption = match (&agent.status, agent.next()) {
        (Status::Working, _) => vec![num(events(agent.queued))],
        (Status::Waiting, Some(next)) => vec![
            Node::Toned {
                text: "next".into(),
                tone: Tone::Neutral,
                mono: false,
            },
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
        Node::Rich {
            text: format!("**{}**", agent.name),
        },
    ];
    head.extend(caption);
    head.push(Node::Spacer);
    if let Some(run) = run {
        head.push(small(button(
            "Open",
            Kind::Ghost,
            OPEN,
            json!({ "run": run }),
        )));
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
            Node::Toned {
                text: trigger.kind_label().into(),
                tone: if trigger.error.is_some() {
                    Tone::Bad
                } else {
                    Tone::Info
                },
                mono: true,
            },
            Node::Mono {
                text: trigger.label(),
            },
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
            Node::Toned {
                text: format!("{} ·", last.line),
                tone: Tone::Neutral,
                mono: false,
            },
            Node::Ago {
                id: format!("agent-{}-last", agent.name),
                at: last.at * 1000,
            },
        ]),
        None => Node::Toned {
            text: "nothing yet".into(),
            tone: Tone::Neutral,
            mono: false,
        },
    }];
    foot.extend(allowance(agent));
    [
        Node::Stack { children: column },
        Node::Stack { children: foot },
    ]
}

/// The New agent form: a name, what it should do, its model, cap and
/// window. Once the host made it, its conversation opens.
pub(super) fn new_agent(view: &mut ViewCx<'_, AgentsUi>) -> Node {
    let form = Form::of(view);
    // The host made it: open its conversation as soon as the window
    // knows it.
    if let Some(name) = &form.making {
        let agent = view.data.agent(name).cloned();
        let ready = agent.as_ref().is_some_and(|agent| agent.chat.is_some())
            || super::conversation_of(name, view).is_some();
        if ready {
            match agent {
                Some(agent) => open(&agent, view),
                None => {
                    if let Some(run) = super::conversation_of(name, view) {
                        view.handle.open_run(&run);
                    }
                }
            }
            super::reset(&view.handle);
        }
    }
    let servers = super::mcp_servers(view.data_of(MCP));
    let taken = {
        let name = form.chosen_name();
        view.data.agent(&name).is_some()
            && form.making.as_deref() != Some(name.as_str())
    };
    new_agent_tree(&form, &servers, taken, view.data)
}

/// The form's tree: `servers` are the person's MCP servers, and `taken`
/// whether an agent has the name it would take.
fn new_agent_tree(
    form: &Form,
    servers: &[String],
    taken: bool,
    overview: &crate::Overview,
) -> Node {
    // A setting of the form: what it decides, and its choices, the one
    // chosen raised. A click keeps the choice under `key`.
    let set = |text: &str, choices: Vec<(String, Value)>, on: Value, key| {
        Node::Setting {
            label: text.into(),
            children: vec![segments(choices, on, SET, json!({ "key": key }))],
        }
    };
    let label = |text: &str| Node::Heading { text: text.into() };
    let suggested = form.suggested();
    let name = form.chosen_name();
    let mut page = vec![
        Node::Header {
            title: "New agent".into(),
            meta: vec![],
            actions: vec![],
        },
        label("Name"),
        Node::Input {
            id: NAME_INPUT.into(),
            placeholder: Some(if suggested.is_empty() {
                "pr-triage".into()
            } else {
                suggested.clone()
            }),
            multiline: false,
            submit: None,
            keep: true,
            secret: false,
            focus: None,
        },
    ];
    if form.name.trim().is_empty() && !suggested.is_empty() {
        page.push(Node::Rich {
            text: format!("Left empty, it is named `{suggested}`."),
        });
    }
    if !name.is_empty() && !crate::valid_name(&name) {
        page.push(told(
            State::Stopped,
            "Lower-case letters, digits and dashes, starting with a letter.",
        ));
    }
    if taken {
        page.push(told(State::Stopped, "An agent has this name already."));
    }
    page.push(label("What it should do"));
    page.push(Node::Input {
        id: PURPOSE_INPUT.into(),
        placeholder: Some(
            "Watch new pull requests on heiko-agent, label them, and tell me \
             when one touches auth."
                .into(),
        ),
        multiline: true,
        submit: None,
        keep: true,
        secret: false,
        focus: None,
    });
    // The model is kept by its id, the default's too, so the choice
    // shown is the one the agent is made with.
    let default_model = overview.default_model();
    page.push(set(
        "Model",
        overview
            .available_models()
            .into_iter()
            .map(|id| (id.clone(), json!(id)))
            .collect(),
        json!(form.model.as_deref().unwrap_or(&default_model)),
        MODEL,
    ));
    page.push(set(
        "Most it may use a day",
        [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000]
            .into_iter()
            .map(|cap: u64| (super::cap_label(cap), json!(cap)))
            .collect(),
        json!(form.daily_cap),
        CAP,
    ));
    page.push(set(
        "Gather events for",
        [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")]
            .into_iter()
            .map(|(seconds, text): (u64, &str)| {
                (text.to_owned(), json!(seconds))
            })
            .collect(),
        json!(form.window_secs),
        WINDOW,
    ));
    if !servers.is_empty() {
        page.push(label("MCP servers it starts with"));
        page.extend(servers.iter().map(|server| {
            let on = form.servers.contains(server);
            let mut next = form.servers.clone();
            if on {
                next.remove(server);
            } else {
                next.insert(server.clone());
            }
            let next = if next.is_empty() {
                Value::Null
            } else {
                json!(next)
            };
            // A click keeps the servers with this one put in or taken
            // out.
            Node::Switch {
                label: server.clone(),
                detail: None,
                on,
                action: SET.into(),
                args: json!({ "key": SERVERS, "value": next }),
            }
        }));
    }
    if let Some(error) = &form.error {
        page.push(told(State::Stopped, error));
    }
    page.push(Node::row([
        Node::Spacer,
        button("Cancel", Kind::Ghost, GO, json!({ "page": OVERVIEW })),
        button(
            if form.making.is_some() {
                "Starting it…"
            } else {
                "Start it"
            },
            Kind::Primary,
            START,
            Value::Null,
        ),
    ]));
    Node::Stack { children: page }
}
