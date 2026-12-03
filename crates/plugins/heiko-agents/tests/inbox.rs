//! What of an agent is in its own project's inbox (ADR 0075): the keys
//! its triggers name that the store lacks, as one item, and that
//! nothing wakes it. What it left the person is `alert`'s.

use std::{collections::BTreeMap, rc::Rc};

use hegel::generators::{self as gs, Generator as _};
use heiko_agent::tool::RunId;
use heiko_agents::{
    Agent,
    NAME,
    OfProject,
    Overview,
    SecretState,
    Settings,
    Status,
    ui::{self, AgentsUi, BROKEN_ITEM, KEYS, KEYS_ITEM, SECTION},
};
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    Handle,
    ViewCx,
    points::{AtProject, InboxItem, InboxMark},
    tree::{MarkState, Node},
    wire::Wired as _,
};

/// The keys an agent may name.
const KEY_NAMES: [&str; 4] = ["github", "linear", "sentry", "slack"];

fn agent(name: &str, status: Status, keys: &[Option<bool>]) -> Agent {
    Agent {
        name: name.into(),
        purpose: String::new(),
        status,
        triggers: Vec::new(),
        versions: Vec::new(),
        used_today: 0,
        cap_today: 1_000_000,
        queued: 0,
        last: None,
        model: "gpt-6-luna".into(),
        effort: "low".into(),
        main: None,
        secrets: KEY_NAMES
            .iter()
            .zip(keys)
            .filter_map(|(name, set)| {
                Some(SecretState {
                    name: (*name).into(),
                    set: (*set)?,
                })
            })
            .collect(),
        sandbox: None,
        notices: Vec::new(),
        scheduled: Vec::new(),
    }
}

/// An agent as one look shows it: each key not named, missing or set;
/// and whether a version of it loads.
#[derive(Debug, Clone)]
struct Look {
    keys: Vec<Option<bool>>,
    broken: bool,
    at_cap: bool,
}

#[hegel::composite]
fn look(tc: &hegel::TestCase) -> Look {
    Look {
        keys: tc.draw(
            gs::vecs(gs::optional(gs::booleans()))
                .min_size(KEY_NAMES.len())
                .max_size(KEY_NAMES.len()),
        ),
        broken: tc.draw(gs::weighted_booleans(0.3)),
        at_cap: tc.draw(gs::booleans()),
    }
}

fn shown(name: &str, look: &Look) -> Agent {
    let status = match (look.broken, look.at_cap) {
        (true, _) => Status::Broken {
            error: format!("{name}: src/agent.luau:3: unexpected symbol"),
        },
        (false, true) => Status::AtCap,
        (false, false) => Status::Waiting,
    };
    agent(name, status, &look.keys)
}

fn missing(look: &Look) -> Vec<&'static str> {
    KEY_NAMES
        .iter()
        .zip(&look.keys)
        .filter(|(_, set)| **set == Some(false))
        .map(|(name, _)| *name)
        .collect()
}

/// The inbox of `project`, as the plugin gives it: `agents` are the
/// overview's, and `projects` say which project is which agent's.
fn inbox_of(
    project: &str,
    agents: &[Agent],
    projects: &BTreeMap<String, OfProject>,
) -> Vec<InboxItem> {
    let overview = Overview {
        agents: agents.to_vec(),
        ..Overview::default()
    };
    let settings = Settings::default();
    let values = heiko_ui_plugin::testing::ProjectValues::new(projects);
    let values = values.refs();
    let params = BTreeMap::new();
    let runs = Vec::new;
    let cards = |_: &RunId| Vec::new();
    let mut view = ViewCx::new(
        &AgentsUi,
        None,
        &overview,
        &settings,
        &values,
        None,
        &params,
        false,
        1400.,
        Handle::new(NAME, Rc::new(|_, _| {})),
        &runs,
        &cards,
    );
    ui::inbox(&AtProject::new(project), &mut view)
}

/// An item as the phone reads it: its wire form, read back.
fn crossed(item: &InboxItem) {
    let wire = item.to_wire().expect("an inbox item crosses");
    let json = serde_json::to_string(&wire).unwrap();
    let back = serde_json::from_str(&json).unwrap();
    assert_eq!(InboxItem::from_wire(back).as_ref(), Some(item));
}

/// However two agents look, over a few looks: each one's own project
/// has one item for its missing keys while any is missing, saying how
/// many and which, under one id; one more while nothing wakes it; and
/// nothing else. A key saved changes the count, and the last one saved
/// takes the item away, alone. A project that is no agent's has none,
/// and neither agent's items are in the other's project. Every item
/// leads to its own project's page and crosses to a phone as it is.
#[hegel::test(test_cases = 300)]
fn an_agents_inbox_holds_its_missing_keys_once(tc: hegel::TestCase) {
    let looks: Vec<(Look, Look)> = tc.draw(
        gs::vecs(gs::tuples!(look(), look()).print_as_debug())
            .min_size(1)
            .max_size(6),
    );
    let projects = BTreeMap::from([
        (
            "p-triage".to_owned(),
            OfProject {
                agent: Some("triage".into()),
            },
        ),
        (
            "p-deps".to_owned(),
            OfProject {
                agent: Some("deps".into()),
            },
        ),
        ("p-code".to_owned(), OfProject { agent: None }),
    ]);
    for (triage, deps) in &looks {
        let agents = [shown("triage", triage), shown("deps", deps)];
        assert!(inbox_of("p-code", &agents, &projects).is_empty());
        assert!(inbox_of("p-unknown", &agents, &projects).is_empty());
        for (project, name, look) in
            [("p-triage", "triage", triage), ("p-deps", "deps", deps)]
        {
            let items = inbox_of(project, &agents, &projects);
            let missing = missing(look);
            let mut expected = Vec::new();
            if !missing.is_empty() {
                expected.push(KEYS_ITEM);
            }
            if look.broken {
                expected.push(BROKEN_ITEM);
            }
            let ids: Vec<&str> =
                items.iter().map(|item| item.id.as_str()).collect();
            assert_eq!(ids, expected, "{name}: {items:?}");
            for item in &items {
                assert_eq!(item.title, name);
                assert!(item.actions.is_empty() && item.prompt.is_empty());
                assert_eq!((&item.run, &item.issue), (&None, &None));
                crossed(item);
            }
            if let Some(keys) = items.iter().find(|item| item.id == KEYS_ITEM)
            {
                assert_eq!(
                    keys.line,
                    match missing.len() {
                        1 => "1 key is not set".to_owned(),
                        n => format!("{n} keys are not set"),
                    }
                );
                let named: Vec<String> = mono(&keys.detail);
                assert_eq!(named, missing, "the keys it names");
                let open = keys.open.as_ref().unwrap();
                assert_eq!(open.link.params["project"], project);
                assert_eq!(open.link.params[SECTION], KEYS);
            }
            if let Some(broken) =
                items.iter().find(|item| item.id == BROKEN_ITEM)
            {
                assert_eq!(
                    broken.mark,
                    InboxMark::Status(MarkState::Failing)
                );
                assert!(
                    format!("{:?}", broken.detail).contains(name),
                    "its own error: {:?}",
                    broken.detail
                );
            }
            // One of its missing keys saved: one less, or none.
            if let Some(saved) = missing.first() {
                let at =
                    KEY_NAMES.iter().position(|key| key == saved).unwrap();
                let mut next = look.clone();
                next.keys[at] = Some(true);
                let after = ui::inbox_items(&shown(name, &next), project);
                let left: Vec<InboxItem> = items
                    .iter()
                    .filter(|item| item.id != KEYS_ITEM || missing.len() > 1)
                    .cloned()
                    .collect();
                assert_eq!(after.len(), left.len());
                for (after, before) in after.iter().zip(&left) {
                    assert_eq!(after.id, before.id);
                    if after.id != KEYS_ITEM {
                        assert_eq!(after, before);
                    }
                }
            }
        }
    }
}

/// Every text set in mono in `node`, in order.
fn mono(node: &Node) -> Vec<String> {
    fn walk(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(piece) => {
                if piece.get("piece").and_then(|p| p.as_str()) == Some("mono")
                {
                    out.extend(
                        piece
                            .get("text")
                            .and_then(|text| text.as_str())
                            .map(str::to_owned),
                    );
                }
                piece.values().for_each(|value| walk(value, out));
            }
            serde_json::Value::Array(children) => {
                children.iter().for_each(|value| walk(value, out));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&node.value(), &mut out);
    out
}

/// An agent with two of three keys missing: one item, `2 keys are not
/// set`, with the key icon, the agent's name, the two names, and the
/// way to its keys. With every key set, and for an agent that names
/// none, nothing.
#[test]
fn two_missing_keys_are_one_item() {
    let triage = agent(
        "triage",
        Status::Waiting,
        &[Some(false), Some(true), Some(false), None],
    );
    let [item] = ui::inbox_items(&triage, "p-7f3a").try_into().unwrap();
    assert_eq!(item.id, KEYS_ITEM);
    assert_eq!(item.mark, InboxMark::Icon(Icon::Key));
    assert_eq!(item.title, "triage");
    assert_eq!(item.line, "2 keys are not set");
    assert_eq!(mono(&item.detail), ["github", "sentry"]);
    let open = item.open.as_ref().unwrap();
    assert_eq!(open.label, "Keys");
    assert_eq!(open.link.page, ui::OVERVIEW);
    assert_eq!(open.link.params["project"], "p-7f3a");
    assert_eq!(open.link.params[SECTION], KEYS);
    crossed(&item);
    let set = agent("triage", Status::Waiting, &[Some(true), Some(true)]);
    assert!(ui::inbox_items(&set, "p-7f3a").is_empty());
    let none = agent("triage", Status::AtCap, &[]);
    assert!(ui::inbox_items(&none, "p-7f3a").is_empty());
    // The row counts the keys and marks nothing.
    let entry = ui::keys_entry(&triage, "p-7f3a").unwrap();
    assert_eq!(entry.detail.as_deref(), Some("3"));
}

/// An agent no version of which loads: one item, with why.
#[test]
fn an_agent_nothing_wakes_is_an_item() {
    let broken = agent(
        "deps",
        Status::Broken {
            error: "src/agent.luau:3: unexpected symbol".into(),
        },
        &[],
    );
    let [item] = ui::inbox_items(&broken, "p-1").try_into().unwrap();
    assert_eq!(item.id, BROKEN_ITEM);
    assert_eq!(item.title, "deps");
    assert_eq!(item.line, "Nothing wakes it");
    assert_eq!(
        item.detail,
        Node::Code {
            lang: None,
            text: "src/agent.luau:3: unexpected symbol".into(),
            first_line: None,
        }
    );
    assert_eq!(item.open.as_ref().unwrap().label, "All agents");
    crossed(&item);
}
