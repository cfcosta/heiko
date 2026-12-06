//! Restoring a phone's Class B state from its own Merkle copy changes
//! nothing (ADR 0072 §6): a phone that has what the computer has, after
//! anti-entropy fetched it, hashes the same again, so the heartbeat that
//! follows asks for nothing more. Were the restore to settle projects,
//! project the Class A state or order runs differently, the roots would
//! move on every round and probes would never stop.

use gpui::{Entity, TestAppContext, VisualTestContext};
use hegel::generators as gs;
use heiko_agent::tool::RunId;
use heiko_crdt::{DotContext, HlcClock, ReplicaId, sync::Domain};
use heiko_ui_plugin::RepoId;
use heiko_ui_remote::{
    Workspace,
    catalog::{Catalog, Project, Repo},
    class_a::ClassAState,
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

/// Projects of repositories with a main run and chats each, and which
/// projects and chats the Class A state hides and closes.
fn world(tc: &hegel::TestCase) -> (Catalog, Vec<RunView>, ClassAState) {
    let replica = ReplicaId::random();
    let mut clock = HlcClock::new(replica);
    let mut crdt = ClassAState::new();
    let mut catalog = Catalog::default();
    let mut runs = Vec::new();
    let projects = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    for p in 0..projects {
        let project = format!("p{p}");
        let repos = tc.draw(gs::integers::<usize>().min_value(1).max_value(2));
        let mut ids = Vec::new();
        for r in 0..repos {
            let name = format!("{project}-r{r}");
            catalog.repos.push(
                Repo::new(&*name, format!("/home/p/{name}"))
                    .in_project(&*project),
            );
            runs.push(
                RunView::new(
                    RunId(format!("{name}-main").into()),
                    "main",
                    "coder",
                    "m",
                )
                .in_project(&*project, &*name),
            );
            for c in 0..tc.draw(gs::integers::<usize>().max_value(2)) {
                let id = format!("{name}-c{c}");
                runs.push(
                    RunView::new(RunId(id.as_str().into()), &*id, "coder", "m")
                        .in_project(&*project, &*name),
                );
                if tc.draw(gs::booleans()) {
                    let stamp = clock.tick(1_000);
                    crdt.set_closed(
                        &RunId(id.as_str().into()),
                        true,
                        replica,
                        stamp,
                    );
                }
            }
            ids.push(RepoId(name));
        }
        catalog.projects.push(Project::new(
            &*project,
            format!("Project {p}"),
            ids,
        ));
        if tc.draw(gs::booleans()) {
            crdt.hide_project(project, replica);
        }
    }
    (catalog, runs, crdt)
}

/// A phone's Class B state, restored from its own Merkle copy, domain by
/// domain, hashes as it did: anti-entropy reaches a fixed point.
#[hegel::test(test_cases = 40)]
fn restoring_from_its_own_merkle_copy_changes_nothing(tc: hegel::TestCase) {
    let (catalog, runs, crdt) = world(&tc);
    let mut cx = TestAppContext::single();
    let (workspace, mut cx) = open(&mut cx, runs, catalog);
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(HostUpdate::ClassADelta(Box::new(crdt)), cx);
    });
    cx.run_until_parked();
    let root = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        workspace.read_with(cx, |ws, _| {
            ws.class_b_merkle()
                .root_digest(ws.crdt(), &DotContext::new())
        })
    };
    let before = root(&workspace, &mut cx);
    let synced = workspace.read_with(&cx, |ws, _| ws.synced());
    for domain in [Domain::Catalog, Domain::Runs] {
        workspace.update(&mut cx, |ws, cx| {
            let merkle = ws.class_b_merkle();
            ws.apply_merkle_domain(domain, &merkle, cx).unwrap();
        });
        cx.run_until_parked();
        assert_eq!(
            root(&workspace, &mut cx),
            before,
            "after restoring {domain:?}"
        );
    }
    assert_eq!(workspace.read_with(&cx, |ws, _| ws.synced()), synced);
}
