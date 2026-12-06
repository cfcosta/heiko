//! Landing through the real host and the workspace (ADR 0014): a fork
//! proposes its landing with `vcs_land` and its card opens once it
//! stops. A fork lands on its parent (ADR 0076), whose head moves; a
//! landing that would conflict is refused and moves nothing. A
//! top-level run lands nowhere: it ships a pull request (ADR 0077).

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

/// Forks `parent` at its latest turn with `prompt`, as the person does
/// from its chat, and returns the fork once the window lists it.
fn fork(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    parent: &RunId,
    prompt: &str,
) -> RunId {
    let before: Vec<RunId> = workspace.read_with(cx, |ws, _| {
        ws.runs().iter().map(|run| run.id.clone()).collect()
    });
    workspace.update(cx, |ws, cx| {
        cx.emit(WorkspaceEvent::Fork {
            run: parent.clone(),
            turn: None,
            prompt: prompt.to_owned(),
            model: ws.next_model().clone(),
            images: Vec::new(),
        });
    });
    let forked = |ws: &Workspace| {
        ws.runs()
            .iter()
            .filter(|run| !before.contains(&run.id))
            .find(|run| run.origin.parent() == Some(parent))
            .map(|run| run.id.clone())
    };
    until(cx, "the fork to start", |cx| {
        workspace.read_with(cx, |ws, _| forked(ws).is_some())
    });
    workspace.read_with(cx, |ws, _| forked(ws).expect("it forked"))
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
fn forks_land_on_their_parent(cx: &mut TestAppContext) {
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

    // A run's repository is mounted in its workspace as `hello/`.
    let readme =
        |text: &str| json!({ "path": "hello/README.md", "content": text });
    let commit = |message: &str| {
        crate::common::script_call("vcs_commit", &json!({ "message": message }))
    };
    let land = crate::common::script_call("vcs_land", &json!({}));
    let llm = ScriptedModel::new()
        // The top-level run the forks come from.
        .turn(|t| t.text("started"))
        // The first fork commits, and proposes its landing.
        .turn(|t| t.tool_call("write", readme("one\n")))
        .turn(|t| t.tool_call("codemode", commit("docs: one")))
        .turn(move |t| t.tool_call("codemode", land))
        .turn(|t| t.text("one is done"))
        // The second changes the same line.
        .turn(|t| t.tool_call("write", readme("two\n")))
        .turn(|t| t.tool_call("codemode", commit("docs: two")))
        .turn(|t| t.text("two is done"));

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
    let trunk = checkout.blocking().trunk().unwrap();

    let main = start(&workspace, &mut cx, "start");
    finished(&workspace, &mut cx, &main);
    let readme_on_main = || {
        let checkout = checkout.blocking();
        let head = checkout
            .head(&heiko_vcs_host::Head::Run(main.clone()))
            .unwrap()
            .expect("main's head");
        checkout
            .file_at(&head, "README.md")
            .unwrap()
            .map(|(bytes, _)| bytes)
    };

    // The first fork proposed its landing: once it stops, the card opens
    // with what landing on its parent would do.
    let one = fork(&workspace, &mut cx, &main, "write one");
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

    // The second fork lands first, cleanly: its parent's head moves, and
    // the parent's chat has the landing's card.
    let two = fork(&workspace, &mut cx, &main, "write two");
    finished(&workspace, &mut cx, &two);
    workspace.update(&mut cx, |ws, cx| ws.land(&two, cx));
    until(&mut cx, "the second fork to land", |cx| {
        workspace.read_with(cx, |ws, _| ws.is_closed(&two))
    });
    assert_eq!(readme_on_main().as_deref(), Some(&b"two\n"[..]));
    let items = host
        .block_on(host.history())
        .unwrap()
        .into_iter()
        .find(|view| view.id == main)
        .expect("main is in history")
        .items;
    assert!(
        items
            .iter()
            .any(|item| matches!(item, Item::Landed(card) if card.from == two)),
        "{items:?}"
    );

    // Now the first fork's landing would conflict: it is refused, and
    // its parent stays as the second left it.
    workspace.update(&mut cx, |ws, cx| ws.preview_landing(&one, cx));
    until(&mut cx, "the new preview", |cx| {
        matches!(
            landing(&workspace, cx, &one),
            Some(LandingState::Preview(Ok(preview))) if !preview.conflicts.is_empty()
        )
    });
    workspace.update(&mut cx, |ws, cx| ws.land(&one, cx));
    until(&mut cx, "the refused landing", |cx| {
        matches!(
            landing(&workspace, cx, &one),
            Some(LandingState::Preview(Err(_)))
        )
    });
    let Some(LandingState::Preview(Err(error))) =
        landing(&workspace, &mut cx, &one)
    else {
        unreachable!()
    };
    assert!(error.contains("conflict"), "{error}");
    workspace.read_with(&cx, |ws, _| assert!(!ws.is_closed(&one)));
    assert_eq!(readme_on_main().as_deref(), Some(&b"two\n"[..]));

    // A top-level run lands nowhere, and trunk never moved.
    let refused = host.block_on(host.land(&main)).unwrap_err();
    assert!(format!("{refused:#}").contains("top-level"), "{refused:#}");
    assert_eq!(checkout.blocking().trunk().unwrap(), trunk);
    llm.assert_exhausted();
}
