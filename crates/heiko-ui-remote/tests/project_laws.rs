//! Projects in the workspace (ADR 0075), under any catalog and any
//! sequence of what the person and the host do to it:
//!
//! - every repository is in exactly one project;
//! - a project's runs are exactly the runs of its repositories, so a
//!   repository that moves takes its runs along;
//! - hiding a project, or removing a repository from one, takes its
//!   runs out of the sidebar, search and the need-you counts, and
//!   History still lists them under the project's name;
//! - a project with no repository left, each removed or moved away, is
//!   not listed, and History still names it;
//! - the selection is always a listed project, and a new run starts in
//!   one of its repositories.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{Entity, TestAppContext, VisualTestContext};
use hegel::generators::{self as gs, Generator as _};
use heiko_agent::tool::RunId;
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_remote::{
    Workspace,
    catalog::{Catalog, Project, Repo},
    repos::TreeRow,
    search::Pick,
    update::HostUpdate,
    view::RunView,
};

fn open(
    cx: &mut TestAppContext,
    runs: Vec<RunView>,
    catalog: Catalog,
) -> (Entity<Workspace>, VisualTestContext) {
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog, window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    (workspace, cx)
}

/// `count` projects, each of one to three repositories with a main chat
/// and up to three chats; a run records the project it started in.
fn world(tc: &hegel::TestCase) -> (Catalog, Vec<RunView>) {
    let projects = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let mut catalog = Catalog::default();
    let mut runs = Vec::new();
    for p in 0..projects {
        let project = format!("p{p}");
        let repos = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let mut ids = Vec::new();
        for r in 0..repos {
            let name = format!("{project}-r{r}");
            let main = RunId(format!("{name}-main").into());
            catalog.repos.push(Repo {
                main: Some(main.clone()),
                ..Repo::new(&*name, format!("/home/p/{name}"))
                    .in_project(&*project)
            });
            runs.push(
                RunView::new(main, "main", "coder", "m")
                    .in_project(&*project, &*name),
            );
            let chats = tc.draw(gs::integers::<usize>().max_value(3));
            for c in 0..chats {
                let id = format!("{name}-c{c}");
                runs.push(
                    RunView::new(RunId(id.as_str().into()), &*id, "coder", "m")
                        .in_project(&*project, &*name),
                );
            }
            ids.push(RepoId(name));
        }
        catalog.projects.push(Project::new(
            &*project,
            format!("Project {p}"),
            ids,
        ));
    }
    (catalog, runs)
}

/// What must hold of `ws` whatever happened.
fn check(ws: &Workspace) {
    let catalog = ws.catalog();
    // Every repository is in exactly one project.
    for repo in &catalog.repos {
        let owners: Vec<&Project> = catalog
            .projects
            .iter()
            .filter(|project| project.repos.contains(&repo.id))
            .collect();
        assert_eq!(
            owners.len(),
            1,
            "{} is in {} projects",
            repo.name,
            owners.len()
        );
        assert_eq!(owners[0].id, repo.project, "{} names another", repo.name);
    }
    // A project's runs are exactly the runs of its repositories.
    let mut seen = BTreeSet::new();
    for project in &catalog.projects {
        let its: BTreeSet<String> = ws
            .runs_of(&project.id)
            .map(|run| run.id.0.to_string())
            .collect();
        let of_repos: BTreeSet<String> = ws
            .runs()
            .iter()
            .filter(|run| {
                run.repos
                    .first()
                    .is_some_and(|home| project.repos.contains(home))
            })
            .map(|run| run.id.0.to_string())
            .collect();
        assert_eq!(its, of_repos, "the runs of {}", project.name);
        // History lists them all, under the project's name.
        let history: BTreeSet<String> = ws
            .history_runs(Some(&project.id))
            .map(|run| run.id.0.to_string())
            .collect();
        assert_eq!(history, its, "History's runs of {}", project.name);
        assert!(!catalog.project_name(&project.id).is_empty());
        seen.extend(its);
    }
    assert_eq!(
        seen.len(),
        ws.runs().len(),
        "a run is in no project, or two"
    );
    assert_eq!(ws.history_runs(None).count(), ws.runs().len());
    // The sidebar lists the listed projects' runs, and no other's.
    let hidden_run = |run: &RunView| {
        let project = catalog.project(ws.project_of(run)).unwrap();
        project.hidden
    };
    let rows = ws.project_rows("");
    for project in &rows {
        assert!(
            !project.project.hidden,
            "{} is hidden",
            project.project.name
        );
        for row in ws.project_tree(project) {
            if let TreeRow::Run { run, .. } = row {
                assert!(!hidden_run(run), "{} is listed", run.id.0);
                assert_eq!(ws.project_of(run), &project.project.id);
            }
        }
    }
    let shown: Vec<&ProjectId> =
        rows.iter().map(|rows| &rows.project.id).collect();
    let should: Vec<&ProjectId> = catalog
        .listed_projects()
        .map(|project| &project.id)
        .collect();
    assert_eq!(shown, should, "the sidebar's projects");
    // Search finds the open project's runs alone, and never a hidden
    // one; the need-you counts leave hidden runs out.
    let open = ws.open_project();
    for run in ws.runs() {
        let found = ws
            .search_hits(&run.title)
            .iter()
            .any(|hit| hit.pick == Pick::Run(run.id.clone()));
        let expected =
            Some(ws.project_of(run)) == open.as_ref() && !hidden_run(run);
        assert_eq!(found, expected, "search for {}", run.id.0);
    }
    // The selection is a listed project, and a new run starts in one of
    // its repositories when it has one; a project may have none (ADR
    // 0076).
    match ws.selected_project() {
        Some(selected) => {
            assert!(catalog.is_listed_project(selected));
            match ws.selected_repo() {
                Some(repo) => {
                    let repo = catalog.repo(repo).unwrap();
                    assert_eq!(&repo.project, selected);
                    assert!(!repo.hidden);
                }
                None => assert!(
                    catalog.repos_of(selected).iter().all(|repo| repo.hidden),
                    "{selected:?} has a repository to start in"
                ),
            }
        }
        None => assert_eq!(catalog.listed_projects().count(), 0),
    }
}

#[test]
fn a_projects_runs_are_its_repositories_runs_whatever_happens() {
    hegel::hegel(|tc| {
        let (catalog, runs) = world(&tc);
        let mut app = TestAppContext::single();
        let (workspace, mut cx) = open(&mut app, runs, catalog);
        workspace.update(&mut cx, |ws, _| check(ws));
        let steps = tc.draw(gs::integers::<usize>().max_value(12));
        for _ in 0..steps {
            let op = tc.draw(gs::integers::<u8>().max_value(5));
            workspace.update(&mut cx, |ws, cx| {
                let projects: Vec<ProjectId> = ws
                    .catalog()
                    .projects
                    .iter()
                    .map(|project| project.id.clone())
                    .collect();
                let repos: Vec<String> = ws
                    .catalog()
                    .repos
                    .iter()
                    .map(|repo| repo.name.clone())
                    .collect();
                let project = tc
                    .draw(gs::sampled_from(projects.clone()).print_as_debug());
                let repo = tc.draw(gs::sampled_from(repos));
                match op {
                    0 => ws.remove_project(&project, cx),
                    1 => ws.remove_repo(&repo, cx),
                    2 => ws.rename_project(&project, "renamed", cx),
                    3 if ws.catalog().is_listed_project(&project) => {
                        ws.choose_project(&project, cx)
                    }
                    // The host moved a repository: its catalog says so.
                    4 => {
                        let mut catalog = ws.catalog().clone();
                        let id = catalog.repo(&repo).unwrap().id.clone();
                        for listed in &mut catalog.projects {
                            listed.repos.retain(|repo| repo != &id);
                        }
                        catalog.project_mut(&project).unwrap().repos.push(id);
                        catalog.repo_mut(&repo).unwrap().project = project;
                        catalog.projects.retain(|p| !p.repos.is_empty());
                        ws.apply(HostUpdate::catalog(catalog), cx);
                    }
                    // The host lists a project again.
                    5 => {
                        let mut catalog = ws.catalog().clone();
                        catalog.project_mut(&project).unwrap().hidden = false;
                        ws.set_catalog(catalog, cx);
                    }
                    _ => {}
                }
            });
            cx.run_until_parked();
            workspace.update(&mut cx, |ws, _| check(ws));
        }
    });
}

/// Pinned: a hidden project's runs leave the sidebar and search, and
/// History still lists them under its name.
#[gpui::test]
fn a_hidden_projects_runs_are_in_history_alone(cx: &mut TestAppContext) {
    let mut catalog = Catalog {
        repos: vec![
            Repo {
                main: Some(RunId("a-main".into())),
                ..Repo::new("a", "/a")
            },
            Repo::new("b", "/b"),
        ],
        ..Default::default()
    };
    catalog.settle_projects();
    let runs = vec![
        RunView::new(RunId("a-main".into()), "main", "coder", "m").in_repo("a"),
        RunView::new(RunId("fix".into()), "fix the door", "coder", "m")
            .in_repo("a"),
        RunView::new(RunId("other".into()), "other", "coder", "m").in_repo("b"),
    ];
    let (workspace, mut cx) = open(cx, runs, catalog);
    let a = ProjectId::from("a");
    workspace.update(&mut cx, |ws, cx| {
        ws.choose_project(&a, cx);
        assert!(
            ws.search_hits("door")
                .iter()
                .any(|hit| hit.pick == Pick::Run(RunId("fix".into())))
        );
        ws.remove_project(&a, cx);
        assert_eq!(ws.selected_project(), Some(&ProjectId::from("b")));
        assert!(ws.project_rows("").iter().all(|rows| rows.project.id != a));
        assert!(
            ws.search_hits("door")
                .iter()
                .all(|hit| { hit.pick != Pick::Run(RunId("fix".into())) })
        );
        assert_eq!(ws.waiting_count(&a), 0);
        let history: Vec<&str> =
            ws.history_runs(Some(&a)).map(|run| &*run.id.0).collect();
        assert_eq!(history, ["a-main", "fix"]);
        assert_eq!(ws.catalog().project_name(&a), "a");
        check(ws);
    });
}

/// Pinned: a repository that moves to another project takes its runs
/// along, whatever project they recorded as they started.
#[gpui::test]
fn a_moved_repository_takes_its_runs_along(cx: &mut TestAppContext) {
    let mut catalog = Catalog {
        repos: vec![Repo::new("a", "/a"), Repo::new("b", "/b")],
        ..Default::default()
    };
    catalog.settle_projects();
    let runs = vec![
        RunView::new(RunId("fix".into()), "fix", "coder", "m").in_repo("b"),
    ];
    let (workspace, mut cx) = open(cx, runs, catalog);
    workspace.update(&mut cx, |ws, cx| {
        let mut moved = ws.catalog().clone();
        moved.repo_mut("b").unwrap().project = "a".into();
        moved.projects.retain(|project| project.id.0 == "a");
        moved.settle_projects();
        ws.set_catalog(moved, cx);
        let a = ProjectId::from("a");
        let of_a: Vec<&str> = ws.runs_of(&a).map(|run| &*run.id.0).collect();
        assert_eq!(of_a, ["fix"]);
        assert_eq!(ws.catalog().repos_of(&"a".into()).len(), 2);
        check(ws);
    });
}

/// Pinned: a project whose other repositories were removed stays listed
/// and selected once its last one moves away, with none (ADR 0076);
/// History still lists the removed ones' runs under its name.
#[gpui::test]
fn a_project_with_no_repository_left_stays_listed(cx: &mut TestAppContext) {
    let mut catalog = Catalog::default();
    let mut runs = Vec::new();
    for (project, repos) in [("p0", 1), ("p1", 1), ("p2", 3), ("p3", 1)] {
        let mut ids = Vec::new();
        for r in 0..repos {
            let name = format!("{project}-r{r}");
            let main = RunId(format!("{name}-main").into());
            catalog.repos.push(Repo {
                main: Some(main.clone()),
                ..Repo::new(&*name, format!("/home/p/{name}"))
                    .in_project(project)
            });
            runs.push(
                RunView::new(main, "main", "coder", "m")
                    .in_project(project, &*name),
            );
            ids.push(RepoId(name));
        }
        catalog.projects.push(Project::new(project, project, ids));
    }
    let (workspace, mut cx) = open(cx, runs, catalog);
    let (p0, p2) = (ProjectId::from("p0"), ProjectId::from("p2"));
    workspace.update(&mut cx, |ws, cx| {
        ws.remove_repo("p2-r0", cx);
        ws.remove_repo("p2-r1", cx);
        ws.choose_project(&p2, cx);
        assert_eq!(ws.selected_repo(), Some("p2-r2"));
        // The host moved the last one to another project.
        let mut moved = ws.catalog().clone();
        let id = moved.repo("p2-r2").unwrap().id.clone();
        moved
            .project_mut(&p2)
            .unwrap()
            .repos
            .retain(|repo| repo != &id);
        moved.project_mut(&p0).unwrap().repos.push(id);
        moved.repo_mut("p2-r2").unwrap().project = p0.clone();
        ws.apply(HostUpdate::catalog(moved), cx);
        assert!(ws.catalog().is_listed_project(&p2));
        assert!(ws.catalog().repos_of(&p2).is_empty());
        assert!(ws.project_rows("").iter().any(|rows| rows.project.id == p2));
        assert_eq!(ws.selected_project(), Some(&p2));
        assert_eq!(ws.selected_repo(), None);
        let history: Vec<&str> =
            ws.history_runs(Some(&p2)).map(|run| &*run.id.0).collect();
        assert_eq!(history, ["p2-r0-main", "p2-r1-main"]);
        assert_eq!(ws.catalog().project_name(&p2), "p2");
        check(ws);
    });
}

/// Pinned: under ADR 0076 a project can remove any repository,
/// including its last one, while keeping its project-owned runs.
#[gpui::test]
fn a_project_keeps_its_last_repository(cx: &mut TestAppContext) {
    let catalog = Catalog {
        projects: vec![Project::new(
            "p",
            "work",
            [RepoId("a".into()), RepoId("b".into())],
        )],
        repos: vec![
            Repo::new("a", "/a").in_project("p"),
            Repo::new("b", "/b").in_project("p"),
        ],
        ..Default::default()
    };
    let runs = vec![
        RunView::new(RunId("in-b".into()), "in b", "coder", "m")
            .in_project("p", "b"),
    ];
    let (workspace, mut cx) = open(cx, runs, catalog);
    workspace.update(&mut cx, |ws, cx| {
        let p = ProjectId::from("p");
        assert_eq!(ws.project_rows("")[0].runs.len(), 1);
        ws.remove_repo("b", cx);
        assert_eq!(ws.catalog().repos_of(&p).len(), 1);
        assert_eq!(ws.project_rows("")[0].runs.len(), 1);
        ws.remove_repo("a", cx);
        assert!(ws.catalog().repos_of(&p).is_empty());
        assert!(ws.catalog().is_listed_project(&p));
        check(ws);
    });
}

/// A catalog whose projects and repositories disagree is settled: every
/// repository ends in exactly one project, whatever was given.
#[test]
fn a_settled_catalog_has_each_repository_in_one_project() {
    hegel::hegel(|tc| {
        let (mut catalog, _) = world(&tc);
        // Scramble: drop projects, name repositories twice, point a
        // repository at a project that is not there.
        let drops = tc.draw(gs::integers::<usize>().max_value(2));
        for _ in 0..drops.min(catalog.projects.len()) {
            let at = tc.draw(
                gs::integers::<usize>().max_value(catalog.projects.len() - 1),
            );
            catalog.projects.remove(at);
        }
        if let Some(first) = catalog.repos.first().map(|repo| repo.id.clone()) {
            for project in &mut catalog.projects {
                if tc.draw(gs::booleans()) {
                    project.repos.push(first.clone());
                }
            }
        }
        if tc.draw(gs::booleans())
            && let Some(repo) = catalog.repos.last_mut()
        {
            repo.project = "nowhere".into();
        }
        catalog.settle_projects();
        let mut owners: BTreeMap<&RepoId, usize> = BTreeMap::new();
        for project in &catalog.projects {
            for repo in &project.repos {
                *owners.entry(repo).or_default() += 1;
            }
        }
        for repo in &catalog.repos {
            assert_eq!(owners.get(&repo.id), Some(&1), "{}", repo.name);
            assert!(catalog.in_project(&repo.project, &repo.id));
        }
        let again = catalog.clone();
        catalog.settle_projects();
        assert_eq!(catalog, again, "settling is idempotent");
    });
}
