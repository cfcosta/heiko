use std::sync::{LazyLock, Mutex};

use heiko_agent::{event::StopReason, tool::RunId};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{
    Declaration,
    Link,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{
        self,
        AtProject,
        IssueBook,
        IssueColumn,
        IssueFilter,
        IssueHead,
        IssueRef,
        IssueView,
        MoveAnswer,
        ProposedMove,
    },
};
use heiko_ui_state::{
    attention::Forecast,
    route::{IssuesView, Route},
    view::{Origin, RunStatus as ViewRunStatus, RunView},
    workspace::headless::HeadlessWorkspace,
};
use serde_json::Value;

use super::{harness::*, *};

const ISSUES_ROOT: &str = r#"
local ui = require("heiko").ui
local issues_board = require("issues-board")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.issues_board then
        return issues_board.render(window.issues_board, window, nav, children)
    end
    return ui.stack({})
end }
"#;

const PLUGIN_NAME: &str = "test-client-issues-board";

static TEST_BOOKS: LazyLock<Mutex<BTreeMap<String, IssueBook>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

struct TestIssuesPlugin;

impl UiPlugin for TestIssuesPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        PLUGIN_NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::ISSUES.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::ISSUES,
            |at: &AtProject, _view: &mut ViewCx<'_, Self>| {
                TEST_BOOKS.lock().unwrap().get(&at.project.0).cloned()
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle
            .act(serde_json::json!({ "action": action, "args": args }));
    }
}

fn install_issues_plugin_and_books(books: BTreeMap<String, IssueBook>) {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new().with(TestIssuesPlugin)
    });
    *TEST_BOOKS.lock().unwrap() = books;
}

fn sample_book() -> IssueBook {
    IssueBook {
        columns: vec![
            IssueColumn {
                id: "ready".into(),
                title: "Ready".into(),
            },
            IssueColumn {
                id: "in_progress".into(),
                title: "In progress".into(),
            },
            IssueColumn {
                id: "review".into(),
                title: "In review".into(),
            },
        ],
        issues: vec![
            IssueHead {
                id: "A".into(),
                title: "Alpha issue A".into(),
                column: "ready".into(),
                priority: "P2".into(),
                tags: vec!["bugs".into(), "done".into()],
                ..Default::default()
            },
            IssueHead {
                id: "B".into(),
                title: "Beta issue B".into(),
                column: "in_progress".into(),
                priority: "P0".into(),
                tags: vec!["p0".into(), "bugs".into(), "done".into()],
                ..Default::default()
            },
            IssueHead {
                id: "C".into(),
                title: "Gamma issue C".into(),
                column: "review".into(),
                priority: "P0".into(),
                tags: vec!["p0".into(), "done".into()],
                ..Default::default()
            },
            IssueHead {
                id: "D".into(),
                title: "Archived done issue D".into(),
                column: "ready".into(),
                priority: "P3".into(),
                tags: vec!["done".into()],
                shown_by: Some("done".into()),
                ..Default::default()
            },
        ],
        moves: vec![ProposedMove {
            id: "mv-1".into(),
            issue: "B".into(),
            run: None,
            to: "review".into(),
            title: "Move B to In review".into(),
            line: "Move B?".into(),
            confirm: MoveAnswer {
                label: "Move to In review".into(),
                action: "confirm".into(),
                args: serde_json::json!({ "move": "mv-1" }),
            },
            refuse: MoveAnswer {
                label: "Keep in In progress".into(),
                action: "refuse".into(),
                args: serde_json::json!({ "move": "mv-1" }),
            },
        }],
        filters: vec![
            IssueFilter {
                id: "p0".into(),
                label: "P0".into(),
            },
            IssueFilter {
                id: "bugs".into(),
                label: "Bugs".into(),
            },
            IssueFilter {
                id: "done".into(),
                label: "All done".into(),
            },
        ],
        views: vec![
            IssueView {
                label: "Graph".into(),
                link: Link::to("heiko-luau-plugins", "luau-plugins")
                    .param("entry", "heiko-issues")
                    .param("page", "board")
                    .param("view", "graph"),
            },
            IssueView {
                label: "Beads".into(),
                link: Link::to("heiko-luau-plugins", "luau-plugins")
                    .param("entry", "heiko-issues")
                    .param("page", "board")
                    .param("view", "beads"),
            },
        ],
        ..Default::default()
    }
}

fn workspace_with_projects() -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([30; 16]));
    ws.apply(
        &HostUpdate::Catalog(Box::new(Catalog {
            projects: vec![
                Project::new("alpha", "Alpha", []),
                Project::new("beta", "Beta", []),
            ],
            ..Default::default()
        })),
        0,
    );
    ws.select_project(&"alpha".into());
    ws.navigate(Route::board());
    ws
}

#[test]
fn client_issue_board_desktop_and_phone_flow_preserves_route_widths_and_graph_params()
 {
    let _guard = TEST_BOOKS.lock().ok();
    drop(_guard);
    install_issues_plugin_and_books(BTreeMap::from([(
        "alpha".to_owned(),
        sample_book(),
    )]));

    for (size, is_phone) in [((1280.0, 800.0), false), ((390.0, 844.0), true)] {
        let mut state =
            RuneShellState::from_workspace(workspace_with_projects(), size.0);
        install_default_root_with(&mut state, ISSUES_ROOT, &["issues-board"]);
        let mut runner = RuneScreenRunner::new(state, size);
        runner.settle();

        // Active contribution owner is heiko-default-root / window, no legacy body adapter.
        let ActiveRoot::Installed {
            id,
            client: Some(live),
            ..
        } = &runner.state().window_root
        else {
            panic!("expected installed Luau root");
        };
        assert_eq!(id.package.as_str(), "heiko-default-root");
        assert_eq!(id.contribution.as_str(), "window");
        assert!(
            !runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("legacy-root-body"))
        );

        // Verify actual grouped IDs, book ordering, and layout widths.
        {
            let live = live.lock().unwrap();
            let board = &live
                .input
                .as_ref()
                .unwrap()
                .issues_board
                .as_ref()
                .unwrap()
                .view;
            let ids: Vec<&str> =
                board.issues.iter().map(|item| item.id.as_str()).collect();
            // D has shown_by = "done", so A, B, C are visible in exact book order.
            assert_eq!(ids, vec!["A", "B", "C"]);
            assert_eq!(board.columns.len(), 3);
            assert_eq!(board.columns[0].count, 1);
            assert_eq!(board.columns[1].count, 1);
            assert_eq!(board.columns[2].count, 1);
        }

        if !is_phone {
            let ready = button_by_label(&runner, "Ready").expect("Ready col");
            let progress = button_by_label(&runner, "In progress")
                .expect("In progress col");
            assert!(
                progress.rect[0] > ready.rect[0],
                "desktop columns sit side-by-side"
            );
            let card_b = button_by_label(&runner, "Beta issue B").unwrap();
            assert!(card_b.rect[2] > 40.0, "card B has readable width");

            // Narrow desktop width keeps cards readable.
            runner.resize(720.0, 600.0);
            let narrow_b = button_by_label(&runner, "Beta issue B").unwrap();
            assert!(narrow_b.rect[2] > 40.0, "narrow card B stays readable");
            runner.resize(size.0, size.1);
        } else {
            // Phone shows only the first column ("Ready") initially.
            assert!(button_by_label(&runner, "Alpha issue A").is_some());
            assert!(button_by_label(&runner, "Beta issue B").is_none());
        }

        // Pick column "In progress" and filter "P0".
        runner.state_mut().take_workspace_events();
        let col_label = if is_phone {
            "In progress (1)"
        } else {
            "In progress"
        };
        click_label(&mut runner, col_label);
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Issues {
                view: IssuesView::Board,
                column: Some("in_progress".into()),
                filters: BTreeSet::new(),
            }
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());

        if is_phone {
            assert!(button_by_label(&runner, "Beta issue B").is_some());
            assert!(button_by_label(&runner, "Alpha issue A").is_none());
        }

        click_label(&mut runner, "P0");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Issues {
                view: IssuesView::Board,
                column: Some("in_progress".into()),
                filters: BTreeSet::from(["p0".into()]),
            }
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());

        // Switch to List -> preserves column and filters.
        click_label(&mut runner, "List");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Issues {
                view: IssuesView::List,
                column: Some("in_progress".into()),
                filters: BTreeSet::from(["p0".into()]),
            }
        );
        assert!(button_by_label(&runner, "Beta issue B").is_some());
        assert!(button_by_label(&runner, "Gamma issue C").is_some());
        assert!(button_by_label(&runner, "Alpha issue A").is_none());

        // Open issue B -> emits no move action; Back restores exact List route.
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Beta issue B");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::issue("B")
        );
        assert!(
            runner.state_mut().take_workspace_events().is_empty(),
            "selecting an issue never dispatches a move"
        );

        runner
            .state_mut()
            .update_workspace(|ws| ((), ws.return_to_issues()));
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Issues {
                view: IssuesView::List,
                column: Some("in_progress".into()),
                filters: BTreeSet::from(["p0".into()]),
            }
        );

        // Switch to Graph -> exact contributed page parameters.
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Graph");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Plugin {
                plugin: "heiko-luau-plugins".into(),
                page: "luau-plugins".into(),
                params: BTreeMap::from([
                    ("entry".into(), "heiko-issues".into()),
                    ("page".into(), "board".into()),
                    ("project".into(), "alpha".into()),
                    ("view".into(), "graph".into()),
                ]),
            }
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }
}

#[test]
fn client_issue_board_reorders_columns_withdraws_contribution_and_isolates_projects()
 {
    install_issues_plugin_and_books(BTreeMap::from([(
        "alpha".to_owned(),
        sample_book(),
    )]));

    let mut state =
        RuneShellState::from_workspace(workspace_with_projects(), 390.0);
    install_default_root_with(&mut state, ISSUES_ROOT, &["issues-board"]);
    let mut runner = RuneScreenRunner::new(state, (390.0, 844.0));
    runner.settle();

    // Select "in_progress" on phone.
    click_label(&mut runner, "In progress (1)");
    assert!(button_by_label(&runner, "Beta issue B").is_some());

    // Reorder columns: [review, in_progress, ready] -> selection preserved by ID ("in_progress").
    {
        let mut books = TEST_BOOKS.lock().unwrap();
        let book = books.get_mut("alpha").unwrap();
        book.columns.reverse();
    }
    runner.invalidate();
    runner.settle();
    assert!(
        button_by_label(&runner, "Beta issue B").is_some(),
        "reordering columns preserves selected column by ID"
    );
    assert!(button_by_label(&runner, "Gamma issue C").is_none());

    // Remove the selected column "in_progress" -> explicit fallback to first column ("review").
    {
        let mut books = TEST_BOOKS.lock().unwrap();
        let book = books.get_mut("alpha").unwrap();
        book.columns.retain(|c| c.id != "in_progress");
    }
    runner.invalidate();
    runner.settle();
    assert!(
        button_by_label(&runner, "Gamma issue C").is_some(),
        "removing selected column falls back explicitly to first column"
    );

    // Select IssuesView::Page(0) (Graph), capture its handle, then withdraw all contributed views.
    runner.state_mut().navigate_workspace(Route::Issues {
        view: IssuesView::Page(0),
        column: None,
        filters: BTreeSet::new(),
    });
    runner.invalidate();
    runner.settle();
    assert!(button_by_label(&runner, "Graph").is_some());

    let (live, stale_graph_handle) = {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed root");
        };
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(ctrl, effect)| {
                matches!(
                    effect,
                    Effect::Dispatch(value)
                        if value.get("kind").and_then(serde_json::Value::as_str)
                            == Some("issues_board_open_view")
                )
                .then_some(ctrl.clone())
            })
            .expect("graph OpenView control");
        let handle = guard.registry.handle(rendered.mount, &control).unwrap();
        (Arc::clone(live), handle)
    };

    {
        let mut books = TEST_BOOKS.lock().unwrap();
        books.get_mut("alpha").unwrap().views.clear();
    }
    runner.invalidate();
    runner.settle();

    // Withdrawn contribution falls back to Board mode, hides Graph, and rejects stale handle.
    assert!(button_by_label(&runner, "Graph").is_none());
    assert!(button_by_label(&runner, "Gamma issue C").is_some());
    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_graph_handle,
        Source::Pointer,
    );
    assert!(matches!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Issues { .. }
    ));

    // Toggle "All done" filter -> reveals archived issue D without hiding A/B/C.
    click_label(&mut runner, "All done");
    click_label(&mut runner, "List");
    assert!(button_by_label(&runner, "Alpha issue A").is_some());
    assert!(button_by_label(&runner, "Beta issue B").is_some());
    assert!(button_by_label(&runner, "Gamma issue C").is_some());
    assert!(button_by_label(&runner, "Archived done issue D").is_some());

    // Switch to project "beta" (no book) -> never renders stale data from "alpha".
    runner
        .state_mut()
        .apply(crate::ShellAction::SelectProject("beta".into()));
    runner.state_mut().navigate_workspace(Route::board());
    runner.invalidate();
    runner.settle();
    assert!(has_text(&runner, "No issues in this project."));
    assert!(button_by_label(&runner, "Alpha issue A").is_none());
    assert!(button_by_label(&runner, "Beta issue B").is_none());
}

#[test]
fn client_issue_board_projects_run_titles_status_marks_blocked_by_start_run_and_new_issue()
 {
    let mut book = IssueBook {
        columns: vec![
            IssueColumn {
                id: "ready".into(),
                title: "Ready".into(),
            },
            IssueColumn {
                id: "in_progress".into(),
                title: "In progress".into(),
            },
            IssueColumn {
                id: "to_land".into(),
                title: "To land".into(),
            },
            IssueColumn {
                id: "blocked".into(),
                title: "Blocked".into(),
            },
        ],
        issues: vec![
            IssueHead {
                id: "is-14cd".into(),
                title: "Jitter on top of the hint".into(),
                column: "ready".into(),
                priority: "P2".into(),
                ..Default::default()
            },
            IssueHead {
                id: "is-3f2a".into(),
                title: "Honor Retry-After on 429 and 503".into(),
                column: "in_progress".into(),
                priority: "P1".into(),
                runs: vec![RunId(Arc::from("run-backoff"))],
                ..Default::default()
            },
            IssueHead {
                id: "is-5d07".into(),
                title: "Audit WebSocket lane transitions".into(),
                column: "in_progress".into(),
                priority: "P1".into(),
                runs: vec![RunId(Arc::from("run-lane-audit"))],
                ..Default::default()
            },
            IssueHead {
                id: "is-8c41".into(),
                title: "Document the Luau plugin hooks".into(),
                column: "in_progress".into(),
                priority: "P2".into(),
                runs: vec![RunId(Arc::from("run-plugin-docs"))],
                ..Default::default()
            },
            IssueHead {
                id: "is-7a20".into(),
                title: "Spread out connection rotations".into(),
                column: "to_land".into(),
                priority: "P2".into(),
                runs: vec![RunId(Arc::from("run-rotation-jitter"))],
                ..Default::default()
            },
            IssueHead {
                id: "is-4e99".into(),
                title: "Document the header's log line".into(),
                column: "blocked".into(),
                priority: "P1".into(),
                waits_on: vec![IssueRef {
                    id: "is-ced7".into(),
                    title: "Log malformed headers once per run".into(),
                }],
                ..Default::default()
            },
        ],
        save: Some("save".into()),
        ..Default::default()
    };

    install_issues_plugin_and_books(BTreeMap::from([(
        "alpha".to_owned(),
        book.clone(),
    )]));

    let mut ws = workspace_with_projects();
    let mut r_backoff = RunView::new(
        RunId(Arc::from("run-backoff")),
        "backoff, fork",
        "coder",
        "gpt-5",
    )
    .in_project("alpha", "alpha");
    r_backoff.status = ViewRunStatus::Finished(StopReason::Stop);

    let mut r_lane = RunView::new(
        RunId(Arc::from("run-lane-audit")),
        "lane-audit",
        "coder",
        "gpt-5",
    )
    .in_project("alpha", "alpha");
    r_lane.status = ViewRunStatus::Finished(StopReason::Error("failed".into()));

    let mut r_docs = RunView::new(
        RunId(Arc::from("run-plugin-docs")),
        "plugin-docs",
        "coder",
        "gpt-5",
    )
    .in_project("alpha", "alpha");
    r_docs.status = ViewRunStatus::Running;

    let mut r_jitter = RunView::new(
        RunId(Arc::from("run-rotation-jitter")),
        "rotation-jitter",
        "coder",
        "gpt-5",
    )
    .in_project("alpha", "alpha")
    .with_origin(Origin::Fork {
        from: RunId(Arc::from("retry-after")),
        turn: 1,
    });
    r_jitter.status = ViewRunStatus::Finished(StopReason::Stop);
    r_jitter.forecast = Some(Forecast {
        changes: 2,
        conflicts: Vec::new(),
    });

    for run in [r_backoff, r_lane, r_docs, r_jitter] {
        ws.apply(&HostUpdate::Run(Box::new(run)), 0);
    }

    let mut state = RuneShellState::from_workspace(ws, 1280.0);
    install_default_root_with(&mut state, ISSUES_ROOT, &["issues-board"]);
    let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));
    runner.settle();

    // Verify projected fields on the live IssuesBoard view.
    let (live, start_run_handle) = {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed Luau root");
        };
        let guard = live.lock().unwrap();
        let board = &guard
            .input
            .as_ref()
            .unwrap()
            .issues_board
            .as_ref()
            .unwrap()
            .view;
        assert!(board.can_create_issue);

        let by_id = |id: &str| {
            board
                .issues
                .iter()
                .find(|item| item.id == id)
                .unwrap_or_else(|| panic!("missing {id}"))
        };
        let ready = by_id("is-14cd");
        assert!(ready.can_start_run);
        assert_eq!(ready.run_title, None);
        assert_eq!(ready.blocked_by, None);

        let backoff = by_id("is-3f2a");
        assert!(!backoff.can_start_run);
        assert_eq!(backoff.run_title.as_deref(), Some("backoff, fork"));
        assert_eq!(backoff.run_status.as_deref(), Some("done"));

        let lane = by_id("is-5d07");
        assert_eq!(lane.run_title.as_deref(), Some("lane-audit"));
        assert_eq!(lane.run_status.as_deref(), Some("failed"));

        let docs = by_id("is-8c41");
        assert_eq!(docs.run_title.as_deref(), Some("plugin-docs"));
        assert_eq!(docs.run_status.as_deref(), Some("working"));

        let jitter = by_id("is-7a20");
        assert_eq!(jitter.run_title.as_deref(), Some("rotation-jitter"));
        assert_eq!(jitter.run_status.as_deref(), Some("ready_to_land"));

        let blocked = by_id("is-4e99");
        assert!(!blocked.can_start_run);
        assert_eq!(blocked.blocked_by.as_deref(), Some("is-ced7"));

        let rendered = guard.rendered.as_ref().unwrap();
        let ctrl = rendered
            .frame
            .targets
            .iter()
            .find_map(|(ctrl, effect)| {
                matches!(
                    effect,
                    Effect::Dispatch(value)
                        if value.get("kind").and_then(serde_json::Value::as_str)
                            == Some("issues_board_start_run")
                            && value.get("id").and_then(serde_json::Value::as_str)
                                == Some("is-14cd")
                )
                .then_some(ctrl.clone())
            })
            .expect("StartRun control for is-14cd");
        let handle = guard.registry.handle(rendered.mount, &ctrl).unwrap();
        (Arc::clone(live), handle)
    };

    // Rendered UI shows actual run titles, blocked_by, Start a run, and New issue — never "1 run".
    assert!(has_text(&runner, "backoff, fork"));
    assert!(has_text(&runner, "lane-audit"));
    assert!(has_text(&runner, "plugin-docs"));
    assert!(has_text(&runner, "rotation-jitter"));
    assert!(!has_text(&runner, "1 run"));
    assert!(has_text(&runner, "Waits on"));
    assert!(has_text(&runner, "is-ced7"));
    assert!(button_by_label(&runner, "Start a run").is_some());
    assert!(button_by_label(&runner, "New issue").is_some());

    // Clicking "Start a run" dispatches launch_issue on the workspace and hides the button while pending.
    click_label(&mut runner, "Start a run");
    assert!(
        runner
            .state()
            .with_workspace(|ws| ws.issue_launch("is-14cd").is_some()),
        "Start a run must start a workspace issue launch"
    );
    assert!(
        button_by_label(&runner, "Start a run").is_none(),
        "Start a run hides while launch is pending"
    );
    // Stale StartRun handle is rejected once pending.
    runner.state_mut().take_workspace_events();
    live.lock().unwrap().activate(
        runner.state_mut(),
        start_run_handle,
        Source::Pointer,
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Clicking "New issue" navigates to Route::NewRun.
    click_label(&mut runner, "New issue");
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::NewRun
    );

    // When book.save is None, New issue button is hidden.
    book.save = None;
    TEST_BOOKS.lock().unwrap().insert("alpha".to_owned(), book);
    runner.state_mut().navigate_workspace(Route::board());
    runner.invalidate();
    runner.settle();
    assert!(button_by_label(&runner, "New issue").is_none());
}
