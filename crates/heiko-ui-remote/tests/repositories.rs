//! The project's Repositories screen (ADR 0075): each of the open
//! project's repositories with its branch, the runs working in it and
//! what is not pushed; a row opens on what is done to that repository
//! alone.

use std::{cell::RefCell, rc::Rc};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_remote::{
    Workspace,
    catalog::{Catalog, Project, Repo},
    route::Route,
    view::RunView,
    workspace::WorkspaceEvent,
};

const PROJECT: &str = "work";

fn id(name: &str) -> RunId {
    RunId(name.into())
}

/// A project of two repositories, the first with changes not pushed,
/// and another project of one.
fn catalog() -> Catalog {
    Catalog {
        projects: vec![
            Project::new(
                PROJECT,
                "Work",
                [RepoId("agent".into()), RepoId("plugins".into())],
            ),
            Project::new("other", "Other", [RepoId("notes".into())]),
        ],
        repos: vec![
            Repo {
                main: Some(id("main")),
                unpushed: 3,
                trunk: Some("trunk".into()),
                forge: Some("me/agent".into()),
                ..Repo::new("agent", "~/agent").in_project(PROJECT)
            },
            Repo::new("plugins", "~/plugins").in_project(PROJECT),
            Repo::new("notes", "~/notes").in_project("other"),
        ],
        pull_requests: true,
        ..Default::default()
    }
}

fn runs() -> Vec<RunView> {
    let mut done = RunView::new(id("done"), "done", "coder", "m")
        .in_project(PROJECT, "agent");
    done.finish_stored(StopReason::Stop, 0., 0.);
    let mut failed = RunView::new(id("failed"), "failed", "coder", "m")
        .in_project(PROJECT, "plugins");
    failed.finish_stored(StopReason::Error("boom".into()), 0., 0.);
    vec![
        RunView::new(id("main"), "main", "coder", "m")
            .in_project(PROJECT, "agent"),
        RunView::new(id("working"), "working", "coder", "m")
            .in_project(PROJECT, "agent"),
        done,
        failed,
        RunView::new(id("elsewhere"), "elsewhere", "coder", "m")
            .in_project("other", "notes"),
    ]
}

type Events = Rc<RefCell<Vec<WorkspaceEvent>>>;

fn open(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext, Events) {
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs(), catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let events = Events::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    workspace
        .update(&mut cx, |ws, cx| ws.open_repositories(&PROJECT.into(), cx));
    cx.run_until_parked();
    (workspace, cx, events)
}

/// `Route::Repositories` is the open project's screen: its crumbs start
/// with the project's name, and the sidebar's row counts its
/// repositories.
#[gpui::test]
fn the_screen_is_the_open_projects(cx: &mut TestAppContext) {
    let (workspace, mut cx, _) = open(cx);
    workspace.update(&mut cx, |ws, cx| {
        assert_eq!(ws.route(), &Route::Repositories);
        assert_eq!(ws.crumbs(), ["Work", "Repositories"]);
        assert_eq!(ws.catalog().repos_of(&PROJECT.into()).len(), 2);
        // Another project's screen is its own.
        ws.choose_project(&"other".into(), cx);
        ws.open_repositories(&"other".into(), cx);
        assert_eq!(ws.crumbs(), ["Other", "Repositories"]);
    });
    assert!(cx.debug_bounds("repositories").is_some());
}

/// "Runs working in it" are the runs at home in the repository that
/// work or wait on the person: a run that finished with nothing left
/// is not among them, nor is another repository's.
#[gpui::test]
fn a_repository_lists_the_runs_working_in_it(cx: &mut TestAppContext) {
    let (workspace, mut cx, _) = open(cx);
    workspace.update(&mut cx, |ws, _| {
        let working = |name: &str| -> Vec<String> {
            let repo = ws.catalog().repo(name).unwrap();
            ws.runs_working_in(repo)
                .iter()
                .map(|run| run.id.0.to_string())
                .collect()
        };
        assert_eq!(working("agent"), ["main", "working"]);
        assert_eq!(working("plugins"), ["failed"]);
        assert_eq!(working("notes"), ["elsewhere"]);
    });
}

/// Push is on the row of a repository with changes not pushed, and
/// pushes that repository: pushing stays per repository.
#[gpui::test]
fn push_is_on_the_repository_with_changes(cx: &mut TestAppContext) {
    let (_workspace, mut cx, events) = open(cx);
    assert!(cx.debug_bounds("push:plugins").is_none());
    let push = cx.debug_bounds("push:agent").expect("it has changes");
    cx.simulate_click(push.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(events.borrow().contains(&WorkspaceEvent::Push {
        repo: "agent".into(),
        fetch: false,
    }));
}

/// A repository's row opens on where it is and what is done to it
/// alone. Removing it asks the host, and takes it off the project here;
/// the project keeps its last repository.
#[gpui::test]
fn a_row_opens_on_what_is_the_repositorys_own(cx: &mut TestAppContext) {
    let (workspace, mut cx, events) = open(cx);
    assert!(cx.debug_bounds("repository-detail:plugins").is_none());
    workspace.update(&mut cx, |ws, cx| ws.toggle_repo_row_menu("plugins", cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("repository-detail:plugins").is_some());
    let remove = cx
        .debug_bounds("repository-remove:plugins")
        .expect("it can be removed");
    cx.simulate_click(remove.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(events.borrow().contains(&WorkspaceEvent::RemoveRepo {
        repo: "plugins".into(),
    }));
    let project = ProjectId::from(PROJECT);
    workspace.update(&mut cx, |ws, cx| {
        assert_eq!(ws.catalog().repos_of(&project).len(), 1);
        // Its runs leave the sidebar; History still lists them.
        assert!(ws.in_removed_repo(ws.run(&id("failed")).unwrap()));
        assert!(
            ws.history_runs(Some(&project))
                .any(|run| run.id == id("failed"))
        );
        ws.toggle_repo_row_menu("agent", cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("repository-remove:agent").is_none(),
        "a project keeps its last repository"
    );
    // Update asks the host for that repository's new commits.
    let update = cx
        .debug_bounds("repository-update:agent")
        .expect("it came from the forge");
    cx.simulate_click(update.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(events.borrow().contains(&WorkspaceEvent::UpdateRepo {
        repo: "agent".into(),
    }));
}

/// The new run's sentence names the repository the run starts in: the
/// project's first unless another of its repositories is chosen, and
/// the event names both the project and that repository.
#[gpui::test]
fn a_new_run_starts_in_a_repository_of_the_open_project(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, events) = open(cx);
    workspace.update(&mut cx, |ws, cx| {
        assert_eq!(ws.selected_repo(), Some("agent"));
        ws.choose_new_run_repo("plugins", cx);
        assert_eq!(ws.selected_repo(), Some("plugins"));
        // A repository of another project is not this one's to start in.
        ws.choose_new_run_repo("notes", cx);
        assert_eq!(ws.selected_repo(), Some("agent"));
        ws.choose_new_run_repo("plugins", cx);
        ws.navigate(Route::NewRun, cx);
        ws.submit_prompt("go".into(), cx);
    });
    cx.run_until_parked();
    assert!(events.borrow().iter().any(|event| matches!(
        event,
        WorkspaceEvent::NewRun { project, repo, .. }
            if *project == PROJECT && repo == "plugins"
    )));
}
