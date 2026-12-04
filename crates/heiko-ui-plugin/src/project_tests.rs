//! A project is the scope of a plugin's data and pages (ADR 0075): the
//! points at a project, their context and its key on the wire, and what
//! a run and the host record of one.

use std::path::PathBuf;

use hegel::{TestCase, generators as gs};

use crate::{
    HostRecord,
    IssueRecord,
    Place,
    ProjectCtx,
    ProjectId,
    RepoId,
    RunKind,
    RunRepos,
    manifest::PointCx as _,
    points::{self, AtProject},
    testing::{project_ctx, repo_ctx, run_ctx},
    wire::AtKey,
};

/// The points at a project carry their names: `SIDEBAR_PROJECT`,
/// `PROJECT_MENU`, `PROJECT_ACTIONS`, and the composer's hint.
#[test]
fn the_points_at_a_project_are_named_for_it() {
    assert_eq!(points::SIDEBAR_PROJECT.name, "heiko.sidebar.project");
    assert_eq!(points::PROJECT_MENU.name, "heiko.sidebar.project.menu");
    assert_eq!(points::PROJECT_ACTIONS.name, "heiko.project.actions");
    assert_eq!(points::COMPOSER_HINT.name, "heiko.project.composer.hint");
    // A kind of heiko's own repository keeps its word: it is about a
    // repository's kind.
    assert_eq!(points::REPO_KIND.name, "heiko.sidebar.kind");
}

/// `AtProject` is keyed by the project's id, and goes over the wire as
/// `AtKey::Project`: a name may change, the id does not.
#[test]
fn at_project_is_keyed_by_the_projects_id() {
    let at = AtProject::new("p-1");
    assert_eq!(at.key(), "p-1");
    assert_eq!(
        at.wire(),
        Some(AtKey::Project {
            project: ProjectId("p-1".into())
        })
    );
    let wire = serde_json::to_value(at.wire().unwrap()).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({ "at": "project", "project": "p-1" })
    );
}

/// A run belongs to a project and works in repositories of it, its home
/// first: `RunCtx::home` is where it started.
#[test]
fn a_run_has_a_project_and_a_home() {
    let run = run_ctx(RunKind::Chat);
    assert_eq!(run.home().name, "repo");
    assert_eq!(run.home().project, run.project.id);
    assert_eq!(run.repos.len(), 1, "exactly one until it may enter another");
    assert!(run.project.repos.contains(run.home()));
}

/// A project's repositories are in its order, each naming the project;
/// one repository makes a project of its own.
#[test]
fn a_project_holds_its_repositories_in_order() {
    let project = project_ctx("work", &["agent", "plugins"]);
    assert_eq!(project.first().unwrap().name, "agent");
    assert_eq!(project.repo("plugins").unwrap().project, project.id);
    assert!(project.repo("other").is_none());
    let alone = ProjectCtx::of_one(repo_ctx("solo", "solo"));
    assert_eq!((alone.id.as_str(), alone.repos.len()), ("solo", 1));
}

/// What the host records as a run starts: its project's id and its
/// repositories' ids, the home first. The names on the wire are pinned.
#[test]
fn the_hosts_record_names_the_project_and_the_repositories() {
    let record = HostRecord {
        project: ProjectId("p-1".into()),
        repos: vec![RepoId("r-1".into())],
        ..HostRecord::default()
    };
    assert_eq!(
        serde_json::to_value(&record).unwrap(),
        serde_json::json!({ "project": "p-1", "repos": ["r-1"] })
    );
}

/// A run's issue is the first any of its records names: its start's, a
/// sub-agent's, or the record stored once the run has one, whichever was
/// stored first. It adds no repository, and the names on the wire are
/// pinned.
#[test]
fn the_hosts_record_reads_the_runs_issue_from_the_first_body_that_names_one() {
    let start = |issue: Option<&str>| {
        serde_json::to_string(&HostRecord {
            project: ProjectId("p-1".into()),
            repos: vec![RepoId("r-1".into())],
            issue: issue.map(str::to_owned),
            ..HostRecord::default()
        })
        .unwrap()
    };
    let named = |issue: &str| {
        serde_json::to_string(&IssueRecord {
            issue: issue.into(),
        })
        .unwrap()
    };
    let later = serde_json::to_string(&HostRecord {
        project: ProjectId("p-1".into()),
        repos: vec![RepoId("r-1".into()), RepoId("r-2".into())],
        ..HostRecord::default()
    })
    .unwrap();
    assert_eq!(named("is-1"), r#"{"issue":"is-1"}"#);
    assert_eq!(
        start(Some("is-1")),
        r#"{"project":"p-1","repos":["r-1"],"issue":"is-1"}"#
    );
    let of = |bodies: &[&String]| {
        HostRecord::of(bodies.iter().map(|body| body.as_str()))
    };
    // None named.
    assert_eq!(of(&[&start(None)]).unwrap().issue, None);
    // Named after the start, and before it.
    let after = of(&[&start(None), &named("is-1"), &later]).unwrap();
    assert_eq!(after.issue.as_deref(), Some("is-1"));
    assert_eq!(after.repos, [RepoId("r-1".into()), RepoId("r-2".into())]);
    let before = of(&[&named("is-1"), &start(None)]).unwrap();
    assert_eq!(before.issue.as_deref(), Some("is-1"));
    assert_eq!(before.repos, [RepoId("r-1".into())]);
    // The first one stays.
    let twice = of(&[&start(None), &named("is-1"), &named("is-2")]).unwrap();
    assert_eq!(twice.issue.as_deref(), Some("is-1"));
    // A sub-agent's start names its caller's.
    let child = of(&[&start(Some("is-3")), &named("is-4")]).unwrap();
    assert_eq!(child.issue.as_deref(), Some("is-3"));
    // An issue alone is no start.
    assert_eq!(of(&[&named("is-1")]), None);
    assert_eq!(IssueRecord::of(&start(Some("is-1"))), None);
}

/// The names a generated project's repositories and requests take: more
/// than a project has, so some name none of it.
const NAMES: [&str; 5] = ["agent", "plugins", "docs", "site", "tools"];

fn draw_name(tc: &TestCase) -> &'static str {
    tc.draw(gs::sampled_from(NAMES.to_vec()))
}

/// A run's mounted repositories from 0 to 5 names, which may repeat.
fn draw_repos(tc: &TestCase) -> (RunRepos, Vec<&'static str>) {
    let raw: Vec<&str> =
        tc.draw(gs::vecs(gs::sampled_from(NAMES.to_vec())).max_size(5));
    let repos = RunRepos::mounted(raw.iter().map(|name| {
        (
            repo_ctx("project", name),
            PathBuf::from(format!("/ws/{name}")),
        )
    }));
    (repos, raw)
}

/// Mounted repositories keep distinct names in insertion order.
#[hegel::test(test_cases = 300)]
fn mounted_repositories_keep_distinct_order(tc: TestCase) {
    let (repos, raw) = draw_repos(&tc);
    let mut expected = Vec::new();
    for name in raw {
        if !expected.contains(&name) {
            expected.push(name);
        }
    }
    let named: Vec<String> =
        repos.all().into_iter().map(|repo| repo.repo.name).collect();
    assert_eq!(named, expected);
}

/// `place` agrees with `get`: `@<name>/<path>` resolves into the
/// mounted repository when `<name>` is mounted, and `Place::Home`
/// otherwise. A path with no `@` is `Place::Home`.
#[hegel::test(test_cases = 300)]
fn place_agrees_with_get(tc: TestCase) {
    let (repos, _) = draw_repos(&tc);
    let name = draw_name(&tc);
    let path = tc.draw(gs::sampled_from(vec![
        "",
        "file.txt",
        "src/lib.rs",
        "../x",
        "a b/c",
    ]));
    let whole = tc.draw(gs::booleans());
    let input = if whole && path.is_empty() {
        format!("@{name}")
    } else {
        format!("@{name}/{path}")
    };
    let expected = match repos.get(name) {
        Some(repo) => Place::In(name.to_owned(), repo.dir.join(path)),
        None => Place::Home,
    };
    assert_eq!(repos.place(&input), expected, "{input}");
    assert_eq!(repos.place(&input[1..]), Place::Home);
    assert_eq!(repos.place(&format!("@{name}.md")), Place::Home);
}
