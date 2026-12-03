//! What heiko-direnv puts in a project's inbox (ADR 0075): each
//! repository's `.envrc` a live run waits on the person to allow, once,
//! with the question's own two answers.

use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use hegel::generators::{self as gs, Generator as _};
use heiko_agent::tool::RunId;
use heiko_direnv::{
    Act,
    DirenvUi,
    NAME,
    ProjectData,
    Record,
    Settings,
    ui::{State, view},
};
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    Handle,
    PluginValue,
    RunInfo,
    ViewCx,
    points::{AtProject, InboxItem, InboxMark},
    tree::Node,
    wire::Wired as _,
};

/// The runs, each with its project: three share one.
const RUNS: [(&str, &str); 4] = [
    ("run-a", "one"),
    ("run-b", "one"),
    ("run-c", "one"),
    ("run-d", "two"),
];
const PROJECTS: [&str; 2] = ["one", "two"];
/// The repositories a run may be in. Each project has its own.
const REPOS: [&str; 2] = ["api", "web"];

fn repo_of(run: usize, repo: usize) -> String {
    format!("{}-{}", RUNS[run].1, REPOS[repo])
}

fn info(run: usize, live: bool) -> RunInfo {
    RunInfo {
        id: RunId(RUNS[run].0.into()),
        project: heiko_ui_plugin::ProjectId(RUNS[run].1.into()),
        repos: Vec::new(),
        issue: None,
        live,
        title: RUNS[run].0.into(),
        answer: None,
        context: 0,
        window: None,
    }
}

/// A run at one look: which repository it is in, whether it is going,
/// and where its environment stands.
#[derive(Debug, Clone)]
struct Look {
    repo: usize,
    live: bool,
    /// 0 nothing yet, 1 asked, 2 loading, 3 loaded, 4 off.
    now: u8,
}

#[hegel::composite]
fn look(tc: &hegel::TestCase) -> Look {
    Look {
        repo: tc.draw(gs::integers().max_value(REPOS.len() - 1)),
        live: tc.draw(gs::weighted_booleans(0.8)),
        now: tc.draw(gs::integers::<u8>().max_value(4)),
    }
}

fn state(run: usize, look: &Look) -> State {
    State {
        now: match look.now {
            0 => None,
            1 => Some(Record::Asked {
                repo: repo_of(run, look.repo),
                envrc: format!("use flake # {}\n", repo_of(run, look.repo)),
            }),
            2 => Some(Record::Loading { since: 0 }),
            3 => Some(Record::Loaded),
            _ => Some(Record::Off),
        },
    }
}

/// The inbox of `project`, as the plugin gives it, over the runs as
/// `looks` show them.
fn inbox_of(project: &str, looks: &[Look]) -> Vec<InboxItem> {
    let runs = || {
        looks
            .iter()
            .enumerate()
            .map(|(run, look)| {
                (info(run, look.live), PluginValue::typed(state(run, look)))
            })
            .collect()
    };
    let params = BTreeMap::new();
    let projects: BTreeMap<String, ProjectData> = BTreeMap::new();
    let values = heiko_ui_plugin::testing::ProjectValues::new(&projects);
    let values = values.refs();
    let settings = Settings::default();
    let cards = |_: &RunId| Vec::new();
    let mut view = ViewCx::new(
        &DirenvUi,
        None,
        &(),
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
    view::inbox(&AtProject::new(project), &mut view)
}

/// An item as the phone reads it: its wire form, read back.
fn crossed(item: &InboxItem) {
    let wire = item.to_wire().expect("an inbox item crosses");
    let json = serde_json::to_string(&wire).unwrap();
    let back = serde_json::from_str(&json).unwrap();
    assert_eq!(InboxItem::from_wire(back).as_ref(), Some(item));
}

/// The repositories live runs of `project` ask about, each with the
/// first of those runs.
fn asking(project: &str, looks: &[Look]) -> BTreeMap<String, usize> {
    let mut asking = BTreeMap::new();
    for (run, look) in looks.iter().enumerate() {
        if RUNS[run].1 == project && look.live && look.now == 1 {
            asking.entry(repo_of(run, look.repo)).or_insert(run);
        }
    }
    asking
}

/// However the runs stand: a project's inbox holds one item for each
/// of its repositories a live run asks about, however many runs ask,
/// held by the first of them; none for a run that is not going, that
/// was answered, or that is another project's. Its two answers are the
/// question's own, for that repository. Answered, as the host answers
/// (every run that asked about the repository loads, or runs without),
/// exactly that item is gone; the others keep their ids. Every item
/// crosses to a phone as it is.
#[hegel::test(test_cases = 300)]
fn the_inbox_holds_each_envrc_that_asks_once(tc: hegel::TestCase) {
    let mut looks: Vec<Look> = tc.draw(
        gs::vecs(look())
            .min_size(RUNS.len())
            .max_size(RUNS.len())
            .print_as_debug(),
    );
    let answers: Vec<(usize, bool)> = tc.draw(
        gs::vecs(gs::tuples!(
            gs::integers().max_value(7_usize),
            gs::booleans()
        ))
        .max_size(4),
    );
    let check = |looks: &[Look]| {
        let mut seen = BTreeSet::new();
        for project in PROJECTS {
            let items = inbox_of(project, looks);
            let asking = asking(project, looks);
            assert_eq!(items.len(), asking.len(), "{items:?}");
            for ((repo, run), item) in asking.iter().zip(&items) {
                assert_eq!(item.id, view::envrc_item_id(repo));
                assert!(seen.insert(item.id.clone()), "{} twice", item.id);
                assert_eq!(item.line, format!("{repo}'s .envrc asks to load"));
                assert_eq!(item.run, Some(RunId(RUNS[*run].0.into())));
                let acts: Vec<Act> = item
                    .actions
                    .iter()
                    .map(|answer| {
                        assert_eq!(answer.action, "act");
                        serde_json::from_value(answer.args.clone()).unwrap()
                    })
                    .collect();
                assert_eq!(
                    acts,
                    [true, false].map(|load| Act::Decide {
                        repo: repo.clone(),
                        load,
                    })
                );
                assert!(item.actions[0].primary && !item.actions[1].primary);
                crossed(item);
            }
        }
    };
    check(&looks);
    for (pick, load) in answers {
        let project = PROJECTS[pick % PROJECTS.len()];
        let before = PROJECTS.map(|p| inbox_of(p, &looks));
        let own = &before[pick % PROJECTS.len()];
        if own.is_empty() {
            continue;
        }
        let item = &own[(pick / PROJECTS.len()) % own.len()];
        let Act::Decide { repo, load: said } = serde_json::from_value(
            item.actions[usize::from(!load)].args.clone(),
        )
        .unwrap() else {
            panic!("a decision");
        };
        assert_eq!(said, load);
        // The host: every workspace of the repository loads or is off.
        for (run, look) in looks.iter_mut().enumerate() {
            if look.now == 1 && repo_of(run, look.repo) == repo {
                look.now = if load { 2 } else { 4 };
            }
        }
        let mut left = before.clone();
        left[pick % PROJECTS.len()].retain(|other| other.id != item.id);
        assert_eq!(PROJECTS.map(|p| inbox_of(p, &looks)), left, "{project}");
        check(&looks);
    }
}

/// Two live runs ask about the same `.envrc`: one item, the first
/// run's, with the file as the question shows it and the two answers.
/// A run that is not going asks nothing.
#[test]
fn two_runs_asking_about_one_envrc_are_one_item() {
    let asks = |live| Look {
        repo: 0,
        live,
        now: 1,
    };
    let idle = Look {
        repo: 1,
        live: true,
        now: 3,
    };
    let looks = [idle.clone(), asks(true), asks(true), idle];
    let [item] = inbox_of("one", &looks).try_into().unwrap();
    assert_eq!(item.id, "envrc:one-api");
    assert_eq!(item.mark, InboxMark::Icon(Icon::Terminal));
    assert_eq!(item.title, "direnv");
    assert_eq!(item.line, "one-api's .envrc asks to load");
    assert_eq!(item.run, Some(RunId("run-b".into())));
    assert_eq!(item.prompt, "Load one-api's .envrc?");
    assert_eq!(
        item.detail,
        Node::Code {
            lang: Some("bash".into()),
            text: "use flake # one-api".into(),
            first_line: None,
        }
    );
    let said: Vec<(&str, bool, &str)> = item
        .actions
        .iter()
        .map(|a| (a.label.as_str(), a.primary, a.said.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("Load it", true, "You let one-api's .envrc load"),
            ("Run without it", false, "You ran without one-api's .envrc"),
        ]
    );
    assert!(inbox_of("two", &looks).is_empty());
    let stopped = [asks(false), asks(false), asks(false), asks(false)];
    assert!(inbox_of("one", &stopped).is_empty());
}
