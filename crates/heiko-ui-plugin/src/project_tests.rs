//! A project is the scope of a plugin's data and pages (ADR 0075): the
//! points at a project, their context and its key on the wire, and what
//! a run and the host record of one.

use crate::{
    HostRecord,
    ProjectCtx,
    ProjectId,
    RepoId,
    RunKind,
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
