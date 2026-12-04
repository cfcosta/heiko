//! The sidebar says what each chat needs of the person: a chat that
//! asks, one ready to land, one that would conflict, one heiko's closing
//! cut off, one that works, and, still listed, one that landed or was
//! dropped. The repository counts those that need the person, the rows
//! keep their order, and a phone that takes the computer's snapshot says
//! the same.

use gpui::{TestAppContext, VisualTestContext};
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_remote::{
    Workspace,
    attention::{Attention, Forecast},
    catalog::{Catalog, Repo},
    repos::TreeRow,
    update::HostUpdate,
    view::{Ending, Origin, RunView},
};

const REPO: &str = "heiko-agent";

fn id(name: &str) -> RunId {
    RunId(name.into())
}

/// A chat forked from main, live until `stop` says otherwise.
fn chat(name: &str, stop: Option<StopReason>) -> RunView {
    let mut view = RunView::new(id(name), name, "coder", "gpt-5.5")
        .in_repo(REPO)
        .with_origin(Origin::Fork {
            from: id("main"),
            turn: 0,
        });
    view.turn = 7;
    if let Some(stop) = stop {
        view.finish_stored(stop, 0.0, 0.0);
    }
    view
}

/// A chat heiko's closing cut off, as history rebuilds it.
fn interrupted() -> RunView {
    let mut view = chat("interrupted", None);
    view.interrupted_stored(0.0, 0.0);
    view
}

fn catalog() -> Catalog {
    Catalog {
        repos: vec![Repo {
            main: Some(id("main")),
            ..Repo::new(REPO, "")
        }],
        open_projects: vec![REPO.into()],
        ..Default::default()
    }
}

/// `catalog` with heiko-memory active among the Luau plugins, its entry in
/// each repository's menu opening the repository's notes.
fn with_memory(mut catalog: Catalog) -> Catalog {
    let declaration = heiko_luau_plugins::Declaration {
        name: heiko_luau_plugins::names::MEMORY.into(),
        project_menu: Some(heiko_luau_plugins::ProjectNav {
            label: "Memory".into(),
            page: "notes".into(),
            icon: "memory".into(),
        }),
        ..Default::default()
    };
    catalog.plugin_data.insert(
        heiko_luau_plugins::NAME.into(),
        heiko_ui_plugin::PluginValue::typed(heiko_luau_plugins::Overview {
            plugins: vec![heiko_luau_plugins::Entry {
                name: heiko_luau_plugins::names::MEMORY.into(),
                description: String::new(),
                version: String::new(),
                standing: heiko_luau_plugins::Standing::Active,
                declaration: Some(declaration),
                tests: Vec::new(),
                keeps_earlier: false,
                built_in: true,
                overrides_built_in: false,
                app: None,
            }],
            ..Default::default()
        }),
    );
    catalog
}

fn runs() -> Vec<RunView> {
    let mut main =
        RunView::new(id("main"), "main", "coder", "gpt-5.5").in_repo(REPO);
    main.finish_stored(StopReason::Stop, 0.0, 0.0);
    vec![
        main,
        chat("working", None),
        chat("asks", None),
        chat("ready", Some(StopReason::Stop)),
        chat("conflict", Some(StopReason::Stop)),
        interrupted(),
    ]
}

/// What each listed row of the repository says, in the sidebar's order.
fn rows(ws: &Workspace) -> Vec<(String, Attention)> {
    let all = ws.project_rows("");
    let tree: Vec<RunView> = all
        .iter()
        .flat_map(|rows| ws.project_tree(rows))
        .filter_map(|row| match row {
            TreeRow::Run { run, .. } => Some(run.clone()),
            TreeRow::Child { .. } => None,
        })
        .collect();
    tree.iter()
        .map(|run| (run.title.clone(), ws.attention(run)))
        .collect()
}

#[gpui::test]
fn the_sidebar_says_what_each_chat_needs(cx: &mut TestAppContext) {
    install_plugins();
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs(), catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    // A phone, with nothing until the computer's snapshot.
    let phone = cx.add_window(|window, cx| {
        Workspace::new("phone", Vec::new(), Catalog::default(), window, cx)
    });
    let phone = phone.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let order_before = workspace.update(&mut cx, |ws, _| {
        rows(ws)
            .into_iter()
            .map(|(title, _)| title)
            .collect::<Vec<_>>()
    });

    let question = "Delete the 3 workspaces with no run, or keep them?";
    // heiko-ask is Luau (ADR 0050): what its view says the run asks.
    let asks = |asks: serde_json::Value| HostUpdate::PluginFold {
        run: id("asks"),
        plugin: heiko_luau_plugins::NAME.into(),
        body: serde_json::to_value(heiko_luau_plugins::Record::View {
            plugin: heiko_luau_plugins::names::ASK.into(),
            view: asks,
        })
        .unwrap(),
    };
    let forecast =
        |run: &str, changes, conflicts: &[&str]| HostUpdate::Forecast {
            run: id(run),
            forecast: Some(Forecast {
                changes,
                conflicts: conflicts
                    .iter()
                    .map(|path| path.to_string())
                    .collect(),
            }),
        };
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(asks(serde_json::json!({ "asks": question })), cx);
        ws.apply(forecast("ready", 2, &[]), cx);
        ws.apply(forecast("conflict", 1, &["a.rs", "b.rs"]), cx);
    });
    cx.run_until_parked();

    let said = workspace.update(&mut cx, |ws, _| rows(ws));
    let said_of = |title: &str| {
        said.iter()
            .find(|(row, _)| row == title)
            .map(|(_, attention)| attention.clone())
            .unwrap_or_else(|| panic!("no row {title}: {said:?}"))
    };
    assert_eq!(said_of("working"), Attention::Working { turn: 7 });
    assert_eq!(
        said_of("asks"),
        Attention::Asks {
            question: question.into()
        }
    );
    assert_eq!(said_of("ready"), Attention::ReadyToLand { changes: 2 });
    assert_eq!(
        said_of("conflict"),
        Attention::WouldConflict {
            files: vec!["a.rs".into(), "b.rs".into()]
        }
    );
    assert_eq!(said_of("interrupted"), Attention::Interrupted);
    assert_eq!(said_of("main"), Attention::Idle);
    // The rows keep their order: a state never moves one.
    let order: Vec<String> =
        said.iter().map(|(title, _)| title.clone()).collect();
    assert_eq!(order, order_before);
    // Asking, ready to land, would conflict and cut off wait on the
    // person.
    let need_you =
        workspace.update(&mut cx, |ws, _| ws.waiting_count(&REPO.into()));
    assert_eq!(need_you, 4);
    // Each row says it with one icon, and the inbox holds the four that
    // wait on the person, each as the one thing it waits for.
    workspace.update(&mut cx, |ws, _| {
        use heiko_ui_kit::assets::State;
        let icon = |name: &str| ws.run_state(ws.run(&id(name)).unwrap());
        assert_eq!(icon("working"), State::Working);
        assert_eq!(icon("asks"), State::Asks);
        assert_eq!(icon("ready"), State::ReadyToLand);
        assert_eq!(icon("conflict"), State::Failing);
        assert_eq!(icon("interrupted"), State::Failing);
        assert_eq!(icon("main"), State::Idle);
        assert_eq!(ws.inbox_count(), 4);
        assert_eq!(ws.waiting_everywhere(), 4);
        use heiko_ui_remote::inbox::Rank;
        let waiting = ws.inbox_waiting();
        let ranks: Vec<(&str, Rank)> = waiting
            .iter()
            .filter_map(|item| {
                Some((item.title.as_str(), item.run.as_ref()?.1))
            })
            .collect();
        assert!(ranks.contains(&("asks", Rank::Ask)), "{waiting:?}");
        assert!(ranks.contains(&("ready", Rank::Land)), "{waiting:?}");
        assert!(ranks.contains(&("conflict", Rank::Stopped)), "{waiting:?}");
        assert!(
            ranks.contains(&("interrupted", Rank::Stopped)),
            "{waiting:?}"
        );
        // What asks is first; nothing is said of the run at work, nor
        // of main at rest.
        assert_eq!(waiting[0].title, "asks");
        assert!(
            waiting.iter().all(|item| {
                item.title != "main" && item.title != "working"
            })
        );
    });

    // A phone takes the computer's snapshot and says the same.
    let snapshot = workspace.read_with(&cx, |ws, _| ws.snapshot());
    phone.update(&mut cx, |ws, cx| ws.apply(snapshot, cx));
    cx.run_until_parked();
    let on_phone = phone.update(&mut cx, |ws, _| {
        let need_you = ws.waiting_count(&REPO.into());
        (rows(ws), need_you)
    });
    assert_eq!(on_phone, (said, 4));

    // Answered, the chat works again; landed, the chat that was ready
    // says so, and no longer needs the person; dropped, the one that
    // would conflict says that. Both stay listed where they were.
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(asks(serde_json::json!({})), cx);
        let view = ws.run(&id("asks")).unwrap().clone();
        assert_eq!(ws.attention(&view), Attention::Working { turn: 7 });
        let landing = heiko_vcs::Landing {
            changes: Vec::new(),
            conflicts: Vec::new(),
            head: "0".repeat(40),
        };
        ws.apply(
            HostUpdate::Landed {
                run: id("ready"),
                landing: Ok(landing),
            },
            cx,
        );
        ws.apply(
            HostUpdate::Dropped {
                run: id("conflict"),
                result: Ok(()),
            },
            cx,
        );
        assert!(ws.is_closed(&id("ready")) && ws.is_closed(&id("conflict")));
        // The one heiko's closing cut off still waits.
        assert_eq!(ws.waiting_count(&REPO.into()), 1);
        let said = rows(ws);
        let order: Vec<&str> =
            said.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(order, order_before);
        let said_of = |title: &str| {
            said.iter()
                .find(|(row, _)| row == title)
                .map(|(_, attention)| attention.clone())
        };
        assert_eq!(said_of("ready"), Some(Attention::Landed));
        assert_eq!(said_of("conflict"), Some(Attention::Dropped));
    });
}

/// A chat closed by hand, without landing or dropping it, leaves the
/// sidebar; one that ended for good stays, as history loads it.
#[gpui::test]
fn closed_chats_leave_the_sidebar_unless_they_ended(cx: &mut TestAppContext) {
    install_plugins();
    cx.update(heiko_ui_remote::init);
    let mut landed = chat("landed", Some(StopReason::Stop));
    landed.ending = Some(Ending::Landed {
        on: id("main"),
        changes: 2,
    });
    let mut dropped = chat("dropped", Some(StopReason::Stop));
    dropped.ending = Some(Ending::Dropped);
    let main = runs().remove(0);
    let runs = vec![
        main,
        chat("closed", Some(StopReason::Stop)),
        landed,
        dropped,
    ];
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    workspace.update(&mut cx, |ws, cx| {
        let closed = Catalog {
            closed_runs: vec![id("landed"), id("dropped"), id("closed")],
            ..catalog()
        };
        ws.set_catalog(closed, cx);
        let said = rows(ws);
        let said_of = |title: &str| {
            said.iter()
                .find(|(row, _)| row == title)
                .map(|(_, attention)| attention.clone())
        };
        assert_eq!(said_of("closed"), None, "{said:?}");
        assert_eq!(said_of("landed"), Some(Attention::Landed));
        assert_eq!(said_of("dropped"), Some(Attention::Dropped));
    });
}

/// Chats waiting in main's landing queue say where they wait, and main
/// says what a turn left in conflict on it, while marked, even once the
/// person put its card away. A phone says the same.
#[gpui::test]
fn queued_chats_and_conflicts_on_main_say_so(cx: &mut TestAppContext) {
    use heiko_ui_remote::{
        attention::Queued,
        queue::{MainConflicts, Waiting},
    };
    install_plugins();
    cx.update(heiko_ui_remote::init);
    let main = runs().remove(0);
    let runs = vec![
        main,
        chat("clean", Some(StopReason::Stop)),
        chat("confirm", Some(StopReason::Stop)),
        chat("idle", Some(StopReason::Stop)),
    ];
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let phone = cx.add_window(|window, cx| {
        Workspace::new("phone", Vec::new(), Catalog::default(), window, cx)
    });
    let phone = phone.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let waiting = |run: &str, conflicts: &[&str], confirmed: &[&str]| Waiting {
        run: run.into(),
        title: run.into(),
        changes: 2,
        conflicts: conflicts.iter().map(|f| f.to_string()).collect(),
        confirmed: confirmed.iter().map(|f| f.to_string()).collect(),
        sub_agent: None,
    };
    let files = vec!["a.rs".to_owned(), "b.rs".to_owned()];
    let marked = |dismissed| MainConflicts {
        files: files.clone(),
        from: Some("clean".into()),
        prompt: "Resolve them.".into(),
        dismissed,
    };
    let said = workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::LandingQueue {
                main: id("main"),
                queue: vec![
                    waiting("clean", &[], &[]),
                    waiting("confirm", &["c.rs"], &[]),
                ],
                conflicts: Some(marked(false)),
            },
            cx,
        );
        rows(ws)
    });
    let said_of = |title: &str| {
        said.iter()
            .find(|(row, _)| row == title)
            .map(|(_, attention)| attention.clone())
            .unwrap_or_else(|| panic!("no row {title}: {said:?}"))
    };
    assert_eq!(
        said_of("main"),
        Attention::ConflictsOnMain {
            files: files.clone()
        }
    );
    assert_eq!(
        said_of("clean"),
        Attention::Queued(Queued {
            position: 1,
            needs_confirmation: false
        })
    );
    assert_eq!(
        said_of("confirm"),
        Attention::Queued(Queued {
            position: 2,
            needs_confirmation: true
        })
    );
    assert_eq!(said_of("idle"), Attention::Idle);
    // Main's conflicts and the chat waiting for a confirmation need the
    // person; the clean one waits on main alone.
    let need_you =
        workspace.update(&mut cx, |ws, _| ws.waiting_count(&REPO.into()));
    assert_eq!(need_you, 2);

    let snapshot = workspace.read_with(&cx, |ws, _| ws.snapshot());
    phone.update(&mut cx, |ws, cx| ws.apply(snapshot, cx));
    cx.run_until_parked();
    let on_phone = phone.update(&mut cx, |ws, _| rows(ws));
    assert_eq!(on_phone, said);

    // Put away, the card goes and the mark stays; resolved, main is
    // idle again, and the queue's chats say so as it drains.
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::LandingQueue {
                main: id("main"),
                queue: vec![waiting("confirm", &["c.rs"], &["c.rs"])],
                conflicts: Some(marked(true)),
            },
            cx,
        );
        let view = ws.run(&id("main")).unwrap().clone();
        assert_eq!(
            ws.attention(&view),
            Attention::ConflictsOnMain {
                files: files.clone()
            }
        );
        ws.apply(
            HostUpdate::LandingQueue {
                main: id("main"),
                queue: vec![waiting("confirm", &["c.rs"], &["c.rs"])],
                conflicts: None,
            },
            cx,
        );
        let said = rows(ws);
        let said_of = |title: &str| {
            said.iter()
                .find(|(row, _)| row == title)
                .map(|(_, attention)| attention.clone())
        };
        assert_eq!(said_of("main"), Some(Attention::Idle));
        assert_eq!(said_of("clean"), Some(Attention::Idle));
        assert_eq!(
            said_of("confirm"),
            Some(Attention::Queued(Queued {
                position: 1,
                needs_confirmation: false
            }))
        );
        assert_eq!(ws.waiting_count(&REPO.into()), 0);
    });
}

/// A chat has every repository of its project mounted (ADR 0076): one it
/// never changed the host says it is landed in, with nothing, and once
/// it lands where it worked it ends and closes, whichever word comes
/// first (found by `offline_model`: it stayed open).
#[gpui::test]
fn a_chat_landed_where_it_worked_ends_past_untouched_repositories(
    cx: &mut TestAppContext,
) {
    use heiko_ui_plugin::{RepoId, vcs::Landing};
    install_plugins();
    cx.update(heiko_ui_remote::init);
    let nothing = || Landing {
        changes: Vec::new(),
        conflicts: Vec::new(),
        head: String::new(),
    };
    let chat = |name: &str| {
        let mut view =
            RunView::new(id(name), name, "coder", "gpt-5.5").in_repo(REPO);
        view.repos.push(RepoId("other".into()));
        view.finish_stored(StopReason::Stop, 0.0, 0.0);
        view
    };
    let main = runs().remove(0);
    let window = cx.add_window(|window, cx| {
        Workspace::new(
            "heiko",
            vec![main, chat("first"), chat("last")],
            catalog(),
            window,
            cx,
        )
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    workspace.update(&mut cx, |ws, cx| {
        // The untouched repository's word first, then its home's.
        ws.apply(
            HostUpdate::LandedIn {
                run: id("first"),
                repo: RepoId("other".into()),
                landing: Ok(nothing()),
            },
            cx,
        );
        assert!(ws.run(&id("first")).unwrap().ending.is_none());
        ws.apply(
            HostUpdate::Landed {
                run: id("first"),
                landing: Ok(nothing()),
            },
            cx,
        );
        assert!(ws.run(&id("first")).unwrap().ending.is_some());
        assert!(ws.is_closed(&id("first")));
        // Its home's first, then the untouched repository's.
        ws.apply(
            HostUpdate::Landed {
                run: id("last"),
                landing: Ok(nothing()),
            },
            cx,
        );
        assert!(ws.run(&id("last")).unwrap().ending.is_none());
        ws.apply(
            HostUpdate::LandedIn {
                run: id("last"),
                repo: RepoId("other".into()),
                landing: Ok(nothing()),
            },
            cx,
        );
        assert!(ws.run(&id("last")).unwrap().ending.is_some());
        assert!(ws.is_closed(&id("last")));
    });
}

/// A top-level chat (ADR 0076) lands on trunk, through the queue of the
/// run its repository's landings go on: queued there, it says its place,
/// as a fork says its place in its parent's.
#[gpui::test]
fn a_top_level_chat_queued_for_trunk_says_its_place(cx: &mut TestAppContext) {
    use heiko_ui_remote::{attention::Queued, queue::Waiting};
    install_plugins();
    cx.update(heiko_ui_remote::init);
    let main = runs().remove(0);
    let mut top =
        RunView::new(id("top"), "top", "coder", "gpt-5.5").in_repo(REPO);
    top.turn = 7;
    top.finish_stored(StopReason::Stop, 0.0, 0.0);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", vec![main, top], catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::LandingQueue {
                main: id("main"),
                queue: vec![Waiting {
                    run: "top".into(),
                    title: "top".into(),
                    changes: 1,
                    conflicts: Vec::new(),
                    confirmed: Vec::new(),
                    sub_agent: None,
                }],
                conflicts: None,
            },
            cx,
        );
        assert_eq!(ws.queued(&id("top")).map(|(at, _)| at), Some(1));
        let view = ws.run(&id("top")).unwrap().clone();
        assert_eq!(
            ws.attention(&view),
            Attention::Queued(Queued {
                position: 1,
                needs_confirmation: false
            })
        );
    });
}

/// A run with forks folds them away, and shows them again; a run with
/// none has nothing to fold. A sub-agent closed with no ending is not
/// listed.
#[gpui::test]
fn a_run_folds_its_children_away(cx: &mut TestAppContext) {
    install_plugins();
    cx.update(heiko_ui_remote::init);
    let mut runs = runs();
    let mut sub = RunView::new(id("sub"), "sub", "coder", "gpt-5.5")
        .in_repo(REPO)
        .with_origin(Origin::SubAgent { parent: id("main") });
    sub.finish_stored(StopReason::Stop, 0.0, 0.0);
    runs.insert(0, sub);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let tree = |ws: &Workspace| -> Vec<(String, Option<bool>)> {
        let all = ws.project_rows("");
        all.iter()
            .flat_map(|rows| ws.project_tree(rows))
            .filter_map(|row| match row {
                TreeRow::Run { run, folded, .. } => {
                    Some((run.title.clone(), folded))
                }
                TreeRow::Child { .. } => None,
            })
            .collect()
    };
    workspace.update(&mut cx, |ws, cx| {
        ws.close_run(&id("sub"), cx);
        let open = tree(ws);
        assert_eq!(open[0], ("main".to_owned(), Some(false)));
        assert!(!open.iter().any(|(title, _)| title == "sub"), "{open:?}");
        ws.toggle_fold(&id("main"), cx);
        assert_eq!(tree(ws), [("main".to_owned(), Some(true))]);
        ws.toggle_fold(&id("main"), cx);
        assert_eq!(tree(ws), open);
    });
}

/// A main chat's crew tray shows only sub-agents still working; finished
/// sub-agents disappear from the tray immediately. Its children list
/// them all, newest first; the sidebar has no row for any, and marks
/// main for them.
#[gpui::test]
fn the_crew_is_this_rounds_sub_agents(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use heiko_agent::{event::RunEvent, tool::ToolOutput};
    use heiko_ui_remote::crew::Standing;

    install_plugins();
    cx.update(heiko_ui_remote::init);
    let mut main =
        RunView::new(id("main"), "main", "coder", "gpt-5.5").in_repo(REPO);
    let spawn = |main: &mut RunView, call: &str, run: &str| {
        main.apply(&RunEvent::ToolStart {
            run: id("main"),
            call_id: call.into(),
            tool: Arc::from("spawn"),
            args: serde_json::json!({ "task": run }),
            parent: None,
        });
        main.apply(&RunEvent::ToolEnd {
            run: id("main"),
            call_id: call.into(),
            output: Arc::new(ToolOutput {
                details: Some(serde_json::json!({ "run": run })),
                ..ToolOutput::text("started")
            }),
            is_error: false,
            parent: None,
        });
    };
    main.push_user("first");
    spawn(&mut main, "c1", "old");
    main.push_user("second");
    spawn(&mut main, "c2", "new");
    main.finish_stored(StopReason::Stop, 0.0, 0.0);
    let sub = |name: &str, finished: bool| {
        let mut view = RunView::new(id(name), name, "coder", "gpt-5.5")
            .in_repo(REPO)
            .with_origin(Origin::SubAgent { parent: id("main") });
        if finished {
            view.finish_stored(StopReason::Stop, 0.0, 0.0);
        }
        view
    };
    let runs = vec![
        sub("working", false),
        sub("new", true),
        sub("old", true),
        main,
    ];
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    workspace.update(&mut cx, |ws, _| {
        let main = ws.run(&id("main")).unwrap();
        let crew: Vec<(String, Standing)> = ws
            .crew(main)
            .into_iter()
            .map(|member| (member.run.title.clone(), member.standing))
            .collect();
        assert_eq!(crew.len(), 1, "{crew:?}");
        assert_eq!(crew[0].0, "working");
        assert!(crew[0].1.is_working());
        assert_eq!(ws.working_crew(&id("main")), 1);
        let listed: Vec<&str> = ws
            .listed_children(main)
            .map(|run| run.title.as_str())
            .collect();
        assert_eq!(listed, ["working", "new", "old"]);
        // No sub-agent counts toward the chats shown.
        let rows = ws.project_rows("");
        assert_eq!(rows[0].older, 0);
        assert_eq!(rows[0].main_children, None);
        assert_eq!(rows[0].total, 1, "main alone");
        for run in ["working", "new"] {
            let view = ws.run(&id(run)).unwrap();
            assert_eq!(ws.listed_as(view), &id("main"));
        }
    });
}

/// A sub-agent has no row in the sidebar (the board `tool-states`): the
/// row of the call that spawned it shows it, and the sidebar marks the
/// run that spawned it. It still says how it stands once it ends: one
/// that finished and one that landed are done, one that failed is
/// dropped; its chat still opens.
#[gpui::test]
fn a_spawned_sub_agent_has_no_row_of_its_own(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use heiko_agent::{event::RunEvent, tool::ToolOutput};
    use heiko_ui_remote::route::Route;

    install_plugins();
    cx.update(heiko_ui_remote::init);
    let main =
        RunView::new(id("main"), "main", "coder", "gpt-5.5").in_repo(REPO);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", vec![main], catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    // The tree's rows: each run's title, how deep it is, and its route.
    let tree = |ws: &Workspace| -> Vec<(String, usize, Option<Route>)> {
        let rows = ws.rows_named(REPO).unwrap();
        ws.project_tree(&rows)
            .into_iter()
            .filter_map(|row| match row {
                TreeRow::Run { run, depth, .. } => {
                    Some((run.title.clone(), depth, row.route()))
                }
                TreeRow::Child { .. } => None,
            })
            .collect()
    };
    let end = |run: &str, stop: StopReason| RunEvent::RunEnd {
        run: id(run),
        parent: Some(id("main")),
        stop,
        cost: 0.0,
    };
    workspace.update(&mut cx, |ws, cx| {
        let event = |event| HostUpdate::Event(event);
        ws.apply(
            event(RunEvent::RunStart {
                run: id("main"),
                parent: None,
                agent: Arc::from("coder"),
                call: None,
            }),
            cx,
        );
        // Main spawns three; `spawn` answers at once.
        for (call, run) in [("c1", "lands"), ("c2", "fails"), ("c3", "works")] {
            ws.apply(
                event(RunEvent::ToolStart {
                    run: id("main"),
                    call_id: call.into(),
                    tool: Arc::from("spawn"),
                    args: serde_json::json!({ "task": run }),
                    parent: None,
                }),
                cx,
            );
            ws.apply(
                event(RunEvent::RunStart {
                    run: id(run),
                    parent: Some(id("main")),
                    agent: Arc::from("coder"),
                    call: Some(call.into()),
                }),
                cx,
            );
            ws.apply(
                event(RunEvent::ToolEnd {
                    run: id("main"),
                    call_id: call.into(),
                    output: Arc::new(ToolOutput {
                        details: Some(serde_json::json!({ "run": run })),
                        ..ToolOutput::text("started")
                    }),
                    is_error: false,
                    parent: None,
                }),
                cx,
            );
        }
        let listed = [("main".to_owned(), 0, Some(Route::Run(id("main"))))];
        assert_eq!(tree(ws), listed, "listed as they start");
        for run in ["lands", "fails", "works"] {
            let view = ws.run(&id(run)).unwrap();
            assert!(
                matches!(ws.attention(view), Attention::Working { .. }),
                "{run} works"
            );
        }
        // Main ends its turn; two of them end, one of them failing.
        ws.apply(event(end("lands", StopReason::Stop)), cx);
        ws.apply(event(end("fails", StopReason::Error("no".into()))), cx);
        ws.apply(
            event(RunEvent::RunEnd {
                run: id("main"),
                parent: None,
                stop: StopReason::Stop,
                cost: 0.0,
            }),
            cx,
        );
        // The host takes the failed one's closing, and lands the other.
        ws.close_run(&id("fails"), cx);
        ws.apply(
            HostUpdate::Landed {
                run: id("lands"),
                landing: Ok(heiko_vcs::Landing {
                    changes: Vec::new(),
                    conflicts: Vec::new(),
                    head: "00".into(),
                }),
            },
            cx,
        );
        assert_eq!(tree(ws), listed, "still listed once they end");
        let said = |run: &str| ws.attention(ws.run(&id(run)).unwrap());
        assert!(matches!(said("works"), Attention::Working { .. }));
        assert_eq!(said("fails"), Attention::Dropped);
        assert_eq!(said("lands"), Attention::Landed);
        for run in ["lands", "fails", "works"] {
            let view = ws.run(&id(run)).unwrap();
            assert_eq!(
                ws.listed_as(view),
                &id("main"),
                "main stands for {run}"
            );
        }
        // Its row opens its chat.
        ws.navigate(Route::Run(id("lands")), cx);
        assert_eq!(ws.route(), &Route::Run(id("lands")));
    });
}

/// The switcher's squares tell repositories apart: one letter, and two
/// where names start alike.
#[test]
fn a_square_whose_name_starts_as_one_before_it_shows_two_letters() {
    let letters = heiko_ui_remote::ui::chrome::switcher_letters(
        ["heiko-agent", "docbert", "homelab.nix", "heiko-design", "…"]
            .into_iter(),
    );
    let shown = |name: &str| letters[name].as_str();
    assert_eq!(shown("docbert"), "D");
    // The first keeps its letter; one after it takes the first pair
    // none before it took.
    assert_eq!(shown("heiko-agent"), "H");
    assert_eq!(shown("homelab.nix"), "Ho");
    assert_eq!(shown("heiko-design"), "He");
    assert_eq!(shown("…"), "?");
}

/// A row says where its run stands with one icon (ADR 0075): at work,
/// asking, ready to land, stopped, or done. Each state has exactly one.
#[test]
fn a_row_says_where_its_run_stands_with_one_icon() {
    use heiko_agent::event::{LimitKind, StopReason};
    use heiko_ui_kit::{assets::State, theme::Tone};
    use heiko_ui_remote::{
        attention::{Queued, rest_state, run_state},
        view::RunStatus,
    };

    let done = RunStatus::Finished(StopReason::Stop);
    let icon = |attention: Attention| run_state(&attention, &done, None);
    assert_eq!(icon(Attention::Working { turn: 1 }), State::Working);
    assert_eq!(
        icon(Attention::Asks {
            question: "?".into()
        }),
        State::Asks
    );
    assert_eq!(
        icon(Attention::ReadyToLand { changes: 3 }),
        State::ReadyToLand
    );
    let queued = |needs_confirmation| {
        Attention::Queued(Queued {
            position: 1,
            needs_confirmation,
        })
    };
    // Queued, it waits to land; queued behind conflicts the person did
    // not confirm, it waits on them.
    assert_eq!(icon(queued(false)), State::ReadyToLand);
    assert_eq!(icon(queued(true)), State::Asks);
    for stopped in [
        Attention::WouldConflict {
            files: vec!["a.rs".into()],
        },
        Attention::ConflictsOnMain {
            files: vec!["a.rs".into()],
        },
        Attention::Interrupted,
        Attention::Failed,
        Attention::Dropped,
    ] {
        assert_eq!(icon(stopped.clone()), State::Failing, "{stopped:?}");
    }
    assert_eq!(icon(Attention::Landed), State::Idle);
    // A run that waits on nothing says how it stopped.
    let rests = |status: RunStatus, goal| {
        assert_eq!(
            run_state(&Attention::Idle, &status, goal),
            rest_state(&status, goal)
        );
        rest_state(&status, goal)
    };
    assert_eq!(rests(done.clone(), None), State::Idle);
    assert_eq!(rests(done.clone(), Some(Tone::Good)), State::Met);
    assert_eq!(rests(done, Some(Tone::Danger)), State::Failing);
    assert_eq!(
        rests(RunStatus::Finished(StopReason::Cancelled), None),
        State::Failing
    );
    assert_eq!(
        rests(RunStatus::Finished(StopReason::Error("x".into())), None),
        State::Failing
    );
    assert_eq!(
        rests(
            RunStatus::Finished(StopReason::Limit(LimitKind::Turns)),
            None
        ),
        State::Limit
    );
    assert_eq!(rests(RunStatus::Interrupted, None), State::Failing);
    assert_eq!(rests(RunStatus::Running, None), State::Working);
    assert_eq!(rests(RunStatus::Planning, None), State::Working);
}

/// A project menu's entry does what it says, not what the row drawn
/// under the menu does: Memory, memory's own entry, opens the project's
/// notes, and Remove from heiko asks the host to stop listing the
/// project, and the menu closes after each.
#[gpui::test]
fn the_project_menu_entries_do_what_they_say(cx: &mut TestAppContext) {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{Modifiers, size};
    use heiko_ui_remote::{route::Route, workspace::WorkspaceEvent};

    install_plugins();
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs(), with_memory(catalog()), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let events: Rc<RefCell<Vec<WorkspaceEvent>>> = Rc::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(gpui::px(1200.), gpui::px(800.)));
    let click = |cx: &mut VisualTestContext, id: &'static str| {
        workspace.update(cx, |ws, cx| ws.toggle_project_menu(&REPO.into(), cx));
        cx.run_until_parked();
        let entry = cx.debug_bounds(id).expect("the menu is drawn");
        cx.simulate_click(entry.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds(id).is_none(), "the menu closed");
    };

    let notes = heiko_luau_plugins::ui::project_page_link(
        heiko_luau_plugins::names::MEMORY,
        "notes",
        REPO,
    );
    click(&mut cx, "link:Memory");
    workspace.update(&mut cx, |ws, _| {
        assert_eq!(ws.selected_project(), Some(&REPO.into()), "its project's");
        assert!(
            matches!(
                ws.route(),
                Route::Plugin { plugin, page, params }
                    if plugin == heiko_luau_plugins::NAME
                        && *page == notes.page
                        && *params == notes.params
            ),
            "the menu opened {:?}",
            ws.route(),
        );
    });

    events.borrow_mut().clear();
    click(&mut cx, "menu-remove");
    assert!(
        events.borrow().iter().any(|event| matches!(
            event,
            WorkspaceEvent::HideProject { project, .. } if *project == REPO
        )),
        "removing asks the host to stop listing the project"
    );
}

/// Gives this process every plugin heiko comes with, once.
fn install_plugins() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        heiko_ui_remote::plugins::install(heiko_plugins::plugins())
    });
}

/// A run's chats are listed newest first, whatever each one's state, as
/// every board of ADR 0075 lists them.
#[gpui::test]
fn chats_are_listed_newest_first(cx: &mut TestAppContext) {
    install_plugins();
    cx.update(heiko_ui_remote::init);

    let main = runs().remove(0);
    let mut landed = chat("landed-newest", Some(StopReason::Stop));
    landed.ending = Some(Ending::Landed {
        on: id("main"),
        changes: 1,
    });
    let finished_new = chat("finished-new", Some(StopReason::Stop));
    let active_mid = chat("active-mid", None);
    let finished_old = chat("finished-old", Some(StopReason::Stop));
    let active_old = chat("active-old", None);

    let runs = vec![
        main,
        landed,
        finished_new,
        active_mid,
        finished_old,
        active_old,
    ];
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();

    workspace.update(&mut cx, |ws, _| {
        let main = ws.run(&id("main")).unwrap();
        let ordered: Vec<&str> = ws
            .listed_children(main)
            .map(|run| run.title.as_str())
            .collect();
        assert_eq!(
            ordered,
            [
                "landed-newest",
                "finished-new",
                "active-mid",
                "finished-old",
                "active-old",
            ]
        );
    });
}

/// A spawned sub-agent with an explicit `title` uses that title in the
/// sidebar and crew tray instead of truncating its `task` prompt.
#[gpui::test]
fn spawned_sub_agent_uses_explicit_title(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use heiko_agent::event::RunEvent;

    install_plugins();
    cx.update(heiko_ui_remote::init);

    let main = runs().remove(0);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", vec![main], catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();

    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::Event(RunEvent::ToolStart {
                run: id("main"),
                call_id: "call-1".into(),
                tool: Arc::from("spawn"),
                args: serde_json::json!({
                    "title": "Benchmark cold build caching",
                    "task": "Do not edit repository files. Run benchmarks..."
                }),
                parent: None,
            }),
            cx,
        );
        ws.apply(
            HostUpdate::Event(RunEvent::RunStart {
                run: id("sub-titled"),
                parent: Some(id("main")),
                agent: Arc::from("coder"),
                call: Some(Arc::from("call-1")),
            }),
            cx,
        );
        let child = ws.run(&id("sub-titled")).expect("sub-agent view");
        assert_eq!(child.title, "Benchmark cold build caching");
    });
}
