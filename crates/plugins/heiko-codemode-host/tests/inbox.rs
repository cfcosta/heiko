//! What codemode puts in a project's inbox (ADR 0075): each request to
//! promote a module to the repository that no one decided, once, with
//! the two decisions the run's panel gives it.

use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use hegel::generators as gs;
use heiko_agent::tool::RunId;
use heiko_codemode::{
    modules::Definition,
    promotion::{Decision, Record, Request, Terminal},
    ui::{self, Action, CodemodeUi, State},
};
use heiko_codemode_host::PLUGIN;
use heiko_ui_plugin::{
    Handle,
    PluginValue,
    RunInfo,
    ViewCx,
    points::{AtProject, InboxItem},
    wire::Wired as _,
};
use serde_json::json;

/// The runs, each with its project: two share one.
const RUNS: [(&str, &str); 3] =
    [("run-a", "one"), ("run-b", "one"), ("run-c", "two")];

fn info(run: usize) -> RunInfo {
    RunInfo {
        id: RunId(RUNS[run].0.into()),
        project: heiko_ui_plugin::ProjectId(RUNS[run].1.into()),
        repos: Vec::new(),
        issue: None,
        live: false,
        title: RUNS[run].0.into(),
        answer: None,
        context: 0,
        window: None,
    }
}

/// The request numbered `n`, of `run`.
fn request(run: usize, n: usize) -> Request {
    Request {
        id: format!("request-{n}"),
        owner: RUNS[run].0.into(),
        repository_scope: "heiko-agent".into(),
        repository_key: "k".repeat(64),
        root: Definition::new(
            format!("module{n}"),
            "return {}".into(),
            json!({}),
            BTreeMap::new(),
        )
        .unwrap(),
        versions: BTreeMap::new(),
        tests: Vec::new(),
        digest: format!("digest-{n}"),
    }
}

/// The inbox of `project`, as the plugin gives it, over what each run's
/// records fold to.
fn inbox_of(project: &str, records: &[Vec<Record>; 3]) -> Vec<InboxItem> {
    let runs = || {
        (0..RUNS.len())
            .map(|run| {
                let state = State {
                    promotions: records[run].clone(),
                    ..State::default()
                };
                (info(run), PluginValue::typed(state))
            })
            .collect()
    };
    let params = BTreeMap::new();
    let repos = BTreeMap::new();
    let cards = |_: &RunId| Vec::new();
    let mut view = ViewCx::new(
        &CodemodeUi,
        None,
        &(),
        &(),
        &repos,
        None,
        &params,
        false,
        1400.,
        Handle::new(PLUGIN, Rc::new(|_, _| {})),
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

/// What happens to the requests.
#[derive(Debug, Clone)]
enum Step {
    /// A run asks to promote a module.
    Ask { run: usize },
    /// The person takes an answer of one of a project's items: which
    /// item, counted round its inbox.
    Answer {
        project: usize,
        item: usize,
        approve: bool,
    },
}

hegel::pretty_print_as_debug!(Step);

#[hegel::composite]
fn step(tc: &hegel::TestCase) -> Step {
    if tc.draw(gs::booleans()) {
        Step::Ask {
            run: tc.draw(gs::integers().max_value(RUNS.len() - 1)),
        }
    } else {
        Step::Answer {
            project: tc.draw(gs::integers().max_value(1_usize)),
            item: tc.draw(gs::integers().max_value(7_usize)),
            approve: tc.draw(gs::booleans()),
        }
    }
}

const PROJECTS: [&str; 2] = ["one", "two"];

/// Whatever the runs ask and the person decides, in whatever order, a
/// project's inbox holds one item for each request of its runs that
/// waits, in the runs' order, and none that was decided or is another
/// project's. An item keeps its id while it waits and shares it with
/// no other; its answers are the panel's own decisions of that exact
/// request, and deciding takes that item away, alone. Every item
/// crosses to a phone as it is.
#[hegel::test(test_cases = 300)]
fn the_inbox_holds_each_request_that_waits_once(tc: hegel::TestCase) {
    let steps: Vec<Step> = tc.draw(gs::vecs(step()).max_size(24));
    let mut records: [Vec<Record>; 3] = Default::default();
    // The requests that wait, by number, with their run.
    let mut waiting: BTreeMap<usize, usize> = BTreeMap::new();
    let mut made = 0;
    let mut ids: BTreeMap<usize, String> = BTreeMap::new();
    for step in steps {
        match step {
            Step::Ask { run } => {
                records[run]
                    .push(Record::Requested(Box::new(request(run, made))));
                waiting.insert(made, run);
                made += 1;
            }
            Step::Answer {
                project,
                item,
                approve,
            } => {
                let before = PROJECTS.map(|p| inbox_of(p, &records));
                if before[project].is_empty() {
                    continue;
                }
                let item = &before[project][item % before[project].len()];
                let answer = &item.actions[usize::from(!approve)];
                assert_eq!(answer.action, "act");
                assert_eq!(answer.primary, approve);
                let Action::Promote {
                    run,
                    request_id,
                    decision,
                } = serde_json::from_value(answer.args.clone()).unwrap()
                else {
                    panic!("a decision: {answer:?}");
                };
                assert_eq!(
                    decision,
                    if approve {
                        Decision::Approved
                    } else {
                        Decision::Declined
                    }
                );
                assert_eq!(item.id, ui::promotion_item_id(&run, &request_id));
                // As the host records it: the request's own terminal.
                let n: usize = request_id
                    .strip_prefix("request-")
                    .and_then(|n| n.parse().ok())
                    .expect("one of the requests");
                let owner = waiting.remove(&n).expect("it waited");
                assert_eq!(RUNS[owner].0, &*run.0);
                assert_eq!(RUNS[owner].1, PROJECTS[project]);
                let asked = request(owner, n);
                records[owner].push(Record::Decided(Terminal {
                    request_id: asked.id,
                    owner: asked.owner,
                    digest: asked.digest,
                    decision,
                }));
                let mut left = before.clone();
                left[project].retain(|other| other.id != item.id);
                assert_eq!(PROJECTS.map(|p| inbox_of(p, &records)), left);
            }
        }
        let mut seen = BTreeSet::new();
        for project in PROJECTS {
            let items = inbox_of(project, &records);
            // The project's runs in order, each one's requests in order.
            let expected: Vec<usize> = (0..RUNS.len())
                .filter(|run| RUNS[*run].1 == project)
                .flat_map(|run| {
                    waiting
                        .iter()
                        .filter(move |(_, of)| **of == run)
                        .map(|(n, _)| *n)
                })
                .collect();
            assert_eq!(items.len(), expected.len(), "{items:?}");
            for (n, item) in expected.into_iter().zip(&items) {
                assert_eq!(item.title, "Modules");
                assert!(item.line.starts_with(&format!("module{n}@")));
                let id = ids.entry(n).or_insert_with(|| item.id.clone());
                assert_eq!(*id, item.id);
                assert!(seen.insert(item.id.clone()), "{} twice", item.id);
                assert_eq!((&item.run, &item.issue), (&None, &None));
                crossed(item);
            }
        }
    }
}

/// One request that waits: `Modules`, the module and its version, the
/// exact request as the panel shows it, and Approve and Decline, which
/// say what the person did. Decided, it is gone; a decision of another
/// digest decides nothing; and a request recorded twice is one item.
#[test]
fn a_request_that_waits_is_one_item() {
    let asked = request(0, 7);
    let version = asked.root.version().to_owned();
    let mut records: [Vec<Record>; 3] = Default::default();
    records[0].push(Record::Requested(Box::new(asked.clone())));
    let [item] = inbox_of("one", &records).try_into().unwrap();
    assert_eq!(item.id, "promotion:run-a:request-7");
    assert_eq!(item.title, "Modules");
    assert_eq!(
        item.line,
        format!("module7@{version} asks to be the repository's")
    );
    assert_eq!(
        item.prompt,
        format!(
            "A run asks to keep module7@{version} for the repository's runs"
        )
    );
    let said: Vec<(&str, bool, String)> = item
        .actions
        .iter()
        .map(|a| (a.label.as_str(), a.primary, a.said.clone()))
        .collect();
    assert_eq!(
        said,
        [
            ("Approve", true, format!("You approved module7@{version}")),
            ("Decline", false, format!("You declined module7@{version}")),
        ]
    );
    assert_eq!(
        item.actions[1].args,
        json!({
            "action": "promote",
            "run": "run-a",
            "request_id": "request-7",
            "decision": "declined",
        })
    );
    let shown = item.detail.value().to_string();
    for part in ["digest-7", "return {}", "heiko-agent"] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
    assert!(inbox_of("two", &records).is_empty());
    // Recorded twice: one item.
    records[0].push(Record::Requested(Box::new(asked.clone())));
    assert_eq!(inbox_of("one", &records), std::slice::from_ref(&item));
    // Another digest's decision is not this request's.
    let terminal = |digest: &str| {
        Record::Decided(Terminal {
            request_id: asked.id.clone(),
            owner: asked.owner.clone(),
            digest: digest.into(),
            decision: Decision::Declined,
        })
    };
    records[0].push(terminal("another"));
    assert_eq!(inbox_of("one", &records), [item]);
    records[0].push(terminal(&asked.digest));
    assert!(inbox_of("one", &records).is_empty());
}
