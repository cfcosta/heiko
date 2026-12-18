//! What `DirenvContributionsSurface` puts in a project's inbox (ADR 0075,
//! ADR 0089): each repository's `.envrc` a live run waits on the person to
//! allow, once, held by the first live run asking for it.

use std::collections::{BTreeMap, BTreeSet};

use hegel::generators::{self as gs, Generator as _};
use heiko_agent::tool::RunId;
use heiko_direnv::{
    NAME,
    Record,
    ui::{State, client_surface::DirenvContributionsSurface},
};
use heiko_ui_plugin::{
    PluginValue,
    Project,
    ProjectId,
    client_surface::{
        ClientSurface,
        ClientSurfaceHost,
        FetchedTreeState,
        SurfaceConnection,
        SurfaceRoute,
        SurfaceRun,
        SurfaceRunSummary,
    },
};
use serde_json::Value;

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

struct InboxHost {
    active_project: String,
    runs: Vec<SurfaceRunSummary>,
}

impl ClientSurfaceHost for InboxHost {
    fn route(&self) -> SurfaceRoute {
        SurfaceRoute::Other
    }
    fn run(&self, _run_id: &RunId) -> Option<SurfaceRun> {
        None
    }
    fn transcript_follow_tail(&self) -> bool {
        false
    }
    fn is_card_expanded(&self, _run_id: &RunId, _call_id: &str) -> bool {
        false
    }
    fn local_ui_raw(&self, _namespace: &str, _key: &str) -> Option<Value> {
        None
    }
    fn merged_plugin_ui(&self, _plugin: &str) -> BTreeMap<String, Value> {
        BTreeMap::new()
    }
    fn fetched_tree(
        &self,
        _plugin: &str,
        _key: &str,
    ) -> Option<FetchedTreeState> {
        None
    }
    fn step_contribution(
        &self,
        _run_id: &RunId,
        _call_id: &str,
    ) -> Option<heiko_ui_plugin::step::Step> {
        None
    }
    fn resolve_repo_name(&self, repo_id: &str) -> String {
        repo_id.to_owned()
    }
    fn active_project_id(&self) -> Option<String> {
        Some(self.active_project.clone())
    }
    fn project_row(&self, project_id: &str) -> Option<Project> {
        Some(Project {
            id: ProjectId(project_id.into()),
            ..Project::default()
        })
    }
    fn synced_runs(&self) -> Vec<SurfaceRunSummary> {
        self.runs.clone()
    }
    fn connection(&self) -> SurfaceConnection {
        SurfaceConnection::default()
    }
}

/// The inbox items of `project`, as `DirenvContributionsSurface` projects them.
fn inbox_of(project: &str, looks: &[Look]) -> Vec<Value> {
    let runs = looks
        .iter()
        .enumerate()
        .map(|(run, look)| SurfaceRunSummary {
            id: RunId(RUNS[run].0.into()),
            project: RUNS[run].1.to_owned(),
            is_live: look.live,
            title: RUNS[run].0.to_owned(),
            in_active_project: RUNS[run].1 == project,
            plugin_states: BTreeMap::from([(
                NAME.to_owned(),
                PluginValue::typed(state(run, look)),
            )]),
        })
        .collect();
    let host = InboxHost {
        active_project: project.to_owned(),
        runs,
    };
    DirenvContributionsSurface
        .capture(&host)
        .and_then(|output| output.view["inbox_pending"].as_array().cloned())
        .unwrap_or_default()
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
/// was answered, or that is another project's. Answered, as the host
/// answers (every run that asked about the repository loads, or runs
/// without), exactly that item is gone; the others keep their ids.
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
                let item_id = item["inbox_item_id"].as_str().unwrap();
                assert_eq!(item_id, format!("envrc:{repo}"));
                assert!(seen.insert(item_id.to_owned()), "{item_id} twice");
                assert_eq!(item["repo"].as_str().unwrap(), repo);
                assert_eq!(item["run_id"].as_str().unwrap(), RUNS[*run].0);
                assert_eq!(item["project_id"].as_str().unwrap(), project);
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
        let repo = item["repo"].as_str().unwrap().to_owned();
        let item_id = item["inbox_item_id"].as_str().unwrap().to_owned();
        // The host: every workspace of the repository loads or is off.
        for (run, look) in looks.iter_mut().enumerate() {
            if look.now == 1 && repo_of(run, look.repo) == repo {
                look.now = if load { 2 } else { 4 };
            }
        }
        let mut left = before.clone();
        left[pick % PROJECTS.len()].retain(|other| {
            other["inbox_item_id"].as_str() != Some(item_id.as_str())
        });
        assert_eq!(PROJECTS.map(|p| inbox_of(p, &looks)), left, "{project}");
        check(&looks);
    }
}
