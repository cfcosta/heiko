//! A project is the scope of a plugin's data and pages (ADR 0075): the
//! points at a project, their context and its key on the wire, and what
//! a run and the host record of one.

use std::path::PathBuf;

use hegel::{TestCase, generators as gs};

use crate::{
    HostEntry,
    HostRecord,
    IssueLink,
    ProjectId,
    RepoId,
    RunRepos,
    testing::repo_ctx,
};

#[test]
fn session_history_has_one_owner_and_one_assignment() {
    let start = |project: &str, issue: Option<&str>| {
        serde_json::to_string(&HostEntry::Session(HostRecord {
            repos: vec![RepoId("repo".into())],
            issue: issue.map(str::to_owned),
            ..HostRecord::new(crate::SessionOwner::Local(ProjectId(
                project.to_owned(),
            )))
        }))
        .unwrap()
    };
    let named = |issue: &str| {
        serde_json::to_string(&HostEntry::Assigned {
            issue: issue.to_owned(),
        })
        .unwrap()
    };
    let of = |bodies: &[&String]| {
        HostRecord::of(bodies.iter().map(|body| body.as_str()))
    };
    let bare = start("a", None);
    let assigned = named("is-1");
    let explicit = start("a", Some("is-1"));
    assert_eq!(of(&[&bare]).unwrap().issue, None);
    assert_eq!(of(&[&start("a", Some(" "))]), None);
    assert_eq!(
        of(&[&bare, &assigned, &explicit]).unwrap().issue.as_deref(),
        Some("is-1")
    );
    assert_eq!(of(&[&assigned, &bare]), None);
    assert_eq!(of(&[&bare, &start("b", None)]), None);
    assert_eq!(of(&[&explicit, &named("is-2")]), None);
    assert_eq!(
        of(&[&bare, &r#"{"kind":"session","issue":"is-1"}"#.to_string()]),
        None
    );
}

#[test]
fn the_same_tracker_link_can_only_announce_the_same_id() {
    let link = IssueLink::default();
    assert!(link.attach("  ").is_err());
    let copy = link.clone();
    link.attach("a").unwrap();
    copy.attach("a").unwrap();
    assert!(copy.attach("b").is_err());
    assert_eq!(link.assignment(), Some("a"));
}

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
    let named: Vec<String> = repos
        .all()
        .iter()
        .map(|repo| repo.repo.name.clone())
        .collect();
    assert_eq!(named, expected);
}

/// `place` agrees with `get`: `@<name>/<path>` resolves into the
/// mounted repository when `<name>` is mounted, and `None`
/// otherwise. A path with no `@` is `None`.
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
    let expected = repos.get(name).map(|repo| repo.dir.join(path));
    assert_eq!(repos.place(&input), expected, "{input}");
    assert_eq!(repos.place(&input[1..]), None);
    assert_eq!(repos.place(&format!("@{name}.md")), None);
}
