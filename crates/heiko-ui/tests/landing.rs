//! Landing through the real host and the workspace (ADR 0014): a run
//! proposes its landing with `vcs_land` and its card opens once it
//! stops. A chat starts on trunk and lands there (ADR 0076), on the run
//! the repository's landings go on, made the first time one is asked
//! for, which commits on trunk: landing moves main; a landing that
//! conflicts starts that run's turn to resolve it, and its commit moves
//! main too.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use heiko_agent::tool::RunId;
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_remote::{
    Workspace,
    catalog::Catalog,
    view::Item,
    workspace::{LandingState, WorkspaceEvent},
};
use heiko_vcs_host::{Checkout, Identity};
use serde_json::json;

use crate::common::LuauSettings as _;

/// Runs GPUI until `done` holds, while runs work on the host's threads:
/// for a minute at most, since landing works real repositories and a full
/// test run loads the machine.
fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    prompt: &str,
) -> RunId {
    let before: Vec<RunId> = workspace.read_with(cx, |ws, _| {
        ws.runs().iter().map(|run| run.id.clone()).collect()
    });
    workspace.update(cx, |ws, cx| {
        // A chat of its own, as "New run" starts one (ADR 0076).
        cx.emit(WorkspaceEvent::NewRun {
            prompt: prompt.to_owned(),
            model: ws.next_model().clone(),
            project: ws.selected_project().cloned().unwrap_or_default(),
            images: Vec::new(),
            issue: None,
        });
    });
    // Not by counting: the run landings go on may reach the list too.
    let started = |ws: &Workspace| {
        ws.runs()
            .iter()
            .filter(|run| !before.contains(&run.id))
            .find(|run| {
                run.items.iter().any(
                    |item| matches!(item, Item::User(text) if text == prompt),
                )
            })
            .map(|run| run.id.clone())
    };
    until(cx, "the run to start", |cx| {
        workspace.read_with(cx, |ws, _| started(ws).is_some())
    });
    workspace.read_with(cx, |ws, _| started(ws).expect("it started"))
}

fn finished(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    run: &RunId,
) {
    until(cx, "the run to finish", |cx| {
        workspace.read_with(cx, |ws, _| {
            ws.run(run).is_some_and(|view| !view.status.is_live())
        })
    });
}

fn landing(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    run: &RunId,
) -> Option<LandingState> {
    workspace.read_with(cx, |ws, _| ws.landing(run).cloned())
}

#[gpui::test]
fn runs_land_on_trunk_and_move_main(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "--quiet"]);
    std::fs::write(src.path().join("README.md"), "hello\n").unwrap();
    git(src.path(), &["add", "README.md"]);
    git(src.path(), &["commit", "--quiet", "-m", "first"]);
    let repos = tempfile::tempdir().unwrap();
    let checkout = heiko_vcs_host::CheckoutRepo::import(
        src.path().to_str().unwrap(),
        repos.path().join("p"),
        Identity::default(),
    )
    .map(Checkout::from)
    .unwrap();

    // A chat's repository is mounted in its workspace as `hello/`; the
    // run landings go on works in the repository itself.
    let readme =
        |text: &str| json!({ "path": "hello/README.md", "content": text });
    let main_readme =
        |text: &str| json!({ "path": "README.md", "content": text });
    let commit = |message: &str| json!({ "message": message });
    let llm = ScriptedModel::new()
        // The first run commits, and proposes its landing.
        .turn(|t| t.tool_call("write", readme("one\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("docs: one")))
        .turn(|t| t.tool_call("vcs_land", json!({})))
        .turn(|t| t.text("one is done"))
        // The second changes the same line.
        .turn(|t| t.tool_call("write", readme("two\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("docs: two")))
        .turn(|t| t.text("two is done"))
        // The first run's resolving turn.
        .turn(|t| t.tool_call("write", main_readme("one and two\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("docs: keep both")))
        .turn(|t| t.text("resolved"));

    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let config = HostConfig {
        credentials: Credentials::new(dir.path().join("config")),
        model: Some("gpt-5.5".into()),
        store: dir.path().join("unused.db"),
        repos: dir.path().join("repos"),
        settings: dir.path().join("models.json"),
        project_list: dir.path().join("projects.json"),
        home: Some(dir.path().join("home")),
        services: Default::default(),
    };
    let agent = heiko_agent::agent::Agent::new(llm.clone()).name("coder");
    heiko::install();
    let (host, events) = Host::with_agent(runtime, agent, store, config);
    // Memory's pass after each run asks the model once more: these
    // scripts answer only the requests they write.
    let host = host.with_luau_settings(
        heiko_luau_plugins::names::MEMORY,
        serde_json::json!({ "after_each_run": false }),
    );
    let host = host.with_repository(
        "hello",
        std::sync::Arc::new(heiko_vcs_host::JjRepository::new(
            checkout.clone(),
            Identity::default(),
        )),
    );
    let host = cx.update(|_, cx| host.attach(&workspace, events, cx));
    // The host shows its catalog from its runtime, a moment after. A
    // project starts with no runs (ADR 0076).
    until(&mut cx, "the host's catalog", |cx| {
        workspace.read_with(cx, |ws, _| !ws.catalog().repos.is_empty())
    });
    workspace.read_with(&cx, |ws, _| assert!(ws.runs().is_empty()));

    // The first run proposed its landing: once it stops, the card opens
    // with what landing on trunk would do.
    let one = start(&workspace, &mut cx, "write one");
    finished(&workspace, &mut cx, &one);
    until(&mut cx, "the proposed landing's preview", |cx| {
        matches!(
            landing(&workspace, cx, &one),
            Some(LandingState::Preview(_))
        )
    });
    let Some(LandingState::Preview(Ok(preview))) =
        landing(&workspace, &mut cx, &one)
    else {
        panic!("{:?}", landing(&workspace, &mut cx, &one));
    };
    assert_eq!(preview.changes.len(), 1);
    assert!(preview.conflicts.is_empty());

    // Landings go on a run of the repository's, which commits on trunk:
    // landing on it moves main. Asking for the preview made it.
    until(&mut cx, "the run landings go on", |cx| {
        workspace.read_with(cx, |ws, _| ws.catalog().repos[0].main.is_some())
    });
    let main = workspace.read_with(&cx, |ws, _| {
        ws.catalog().repos[0]
            .main
            .clone()
            .expect("the run landings go on")
    });
    // It is no chat of the sidebar's: the host's history has it.
    let main_items = || {
        host.block_on(host.history())
            .unwrap()
            .into_iter()
            .find(|view| view.id == main)
            .expect("the run landings go on is in history")
            .items
    };

    // The second run lands on trunk first, cleanly: main moves.
    let two = start(&workspace, &mut cx, "write two");
    finished(&workspace, &mut cx, &two);
    workspace.update(&mut cx, |ws, cx| ws.land(&two, cx));
    until(&mut cx, "the second run to land", |cx| {
        workspace.read_with(cx, |ws, _| ws.is_closed(&two))
    });
    // Its newest card is the landing's (history closes a stored run's
    // items with its stop).
    let items = main_items();
    let card = items.iter().rev().find_map(|item| match item {
        Item::Landed(card) => Some(card),
        _ => None,
    });
    assert!(card.is_some_and(|card| card.from == two), "{items:?}");
    let trunk = checkout.blocking().trunk().unwrap();
    assert_eq!(
        checkout
            .blocking()
            .file_at(&trunk, "README.md")
            .unwrap()
            .unwrap()
            .0,
        b"two\n"
    );

    // Now the first run's landing conflicts: the run landings go on
    // resolves it in a turn heiko starts, and its commit moves main.
    workspace.update(&mut cx, |ws, cx| ws.preview_landing(&one, cx));
    until(&mut cx, "the new preview", |cx| {
        matches!(
            landing(&workspace, cx, &one),
            Some(LandingState::Preview(_))
        )
    });
    let Some(LandingState::Preview(Ok(preview))) =
        landing(&workspace, &mut cx, &one)
    else {
        panic!("{:?}", landing(&workspace, &mut cx, &one));
    };
    assert_eq!(preview.conflicts, ["README.md"]);
    workspace.update(&mut cx, |ws, cx| ws.land(&one, cx));
    until(&mut cx, "the run landings go on to resolve", |cx| {
        checkout
            .blocking()
            .file_at(&checkout.blocking().trunk().unwrap(), "README.md")
            .unwrap()
            .is_some_and(|(bytes, _)| bytes == b"one and two\n")
            && workspace.read_with(cx, |ws, _| ws.is_closed(&one))
            && !host.is_running(&main)
    });
    let heiko = main_items().into_iter().find_map(|item| match item {
        Item::Heiko(text) => Some(text),
        _ => None,
    });
    let heiko = heiko.expect("heiko's resolving turn");
    assert!(heiko.contains("`README.md`"), "{heiko}");
    llm.assert_exhausted();
    let trunk = checkout.blocking().trunk().unwrap();
    assert_eq!(
        checkout
            .blocking()
            .file_at(&trunk, "README.md")
            .unwrap()
            .unwrap()
            .0,
        b"one and two\n"
    );
    let log: Vec<String> = checkout
        .blocking()
        .stack(&trunk)
        .unwrap()
        .into_iter()
        .map(|change| change.description.trim().to_owned())
        .collect();
    assert!(log.is_empty(), "trunk is the stack's end: {log:?}");
}
