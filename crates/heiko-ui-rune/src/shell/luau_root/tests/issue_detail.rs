use std::sync::{LazyLock, Mutex};

use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::issue_detail::{Action, Binding, LaunchPhase};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{
        self,
        AtProject,
        IssueBook,
        IssueColumn,
        IssueHead,
        IssuePr,
        IssueRef,
        MoveAnswer,
        ProposedMove,
    },
};
use heiko_ui_state::{
    route::{IssuesView, Route},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde_json::Value;

use super::*;

const ISSUE_DETAIL_ROOT: &str = r#"
local ui = require("heiko").ui
local issue_detail = require("issue-detail")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.issue_detail then
        return issue_detail.render(window.issue_detail, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const PLUGIN_NAME: &str = "test-client-issue-detail";

static TEST_BOOKS: LazyLock<Mutex<BTreeMap<String, IssueBook>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

struct TestIssueDetailPlugin;

impl UiPlugin for TestIssueDetailPlugin {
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

fn install_plugin_and_books(books: BTreeMap<String, IssueBook>) {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new().with(TestIssueDetailPlugin)
    });
    *TEST_BOOKS.lock().unwrap() = books;
}

fn install_issue_detail_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), ISSUE_DETAIL_ROOT.into()),
                (
                    "issue-detail".into(),
                    include_str!(
                        "../../../../../../client/default/src/issue-detail.luau"
                    )
                    .into(),
                ),
                (
                    "issue-triage".into(),
                    include_str!(
                        "../../../../../../client/default/src/issue-triage.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn sample_alpha_book() -> IssueBook {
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
        ],
        issues: vec![
            IssueHead {
                id: "A".into(),
                title: "Alpha issue A".into(),
                description: "Foundational task A".into(),
                column: "ready".into(),
                priority: "P2".into(),
                blocks: vec![IssueRef {
                    id: "B".into(),
                    title: "Beta issue B".into(),
                }],
                ..Default::default()
            },
            IssueHead {
                id: "B".into(),
                title: "Beta issue B".into(),
                description: "Depends on A".into(),
                column: "in_progress".into(),
                priority: "P0".into(),
                tags: vec!["p0".into(), "bugs".into()],
                runs: vec![RunId("run-b".into())],
                waits_on: vec![IssueRef {
                    id: "A".into(),
                    title: "Alpha issue A".into(),
                }],
                prs: vec![IssuePr {
                    repo: "acme/app".into(),
                    number: 17,
                    state: "open".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        ],
        moves: vec![ProposedMove {
            id: "mv-b".into(),
            issue: "B".into(),
            run: None,
            to: "ready".into(),
            title: "Move B to Ready".into(),
            line: "Move B?".into(),
            confirm: MoveAnswer {
                label: "Move to Ready".into(),
                action: "confirm".into(),
                args: serde_json::json!({ "move": "mv-b" }),
            },
            refuse: MoveAnswer {
                label: "Keep".into(),
                action: "refuse".into(),
                args: serde_json::json!({ "move": "mv-b" }),
            },
        }],
        edit: Some("edit".into()),
        ..Default::default()
    }
}

fn sample_beta_book() -> IssueBook {
    IssueBook {
        columns: vec![IssueColumn {
            id: "ready".into(),
            title: "Ready".into(),
        }],
        issues: vec![IssueHead {
            id: "B".into(),
            title: "Beta project issue B".into(),
            description: "Different project, same ID".into(),
            column: "ready".into(),
            priority: "P3".into(),
            ..Default::default()
        }],
        edit: Some("edit".into()),
        ..Default::default()
    }
}

fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<rune::ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let el = button_by_label(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let key = el.key.expect("button key");
    runner.click(&key).unwrap();
}

fn has_visible_text(runner: &RuneScreenRunner, text: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(text)
                || el.label.as_deref() == Some(text))
    })
}

fn workspace_with_projects() -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([31; 16]));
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
    ws.navigate(Route::Issues {
        view: IssuesView::List,
        column: Some("in_progress".into()),
        filters: BTreeSet::from(["p0".into()]),
    });
    ws.navigate(Route::issue("B"));
    ws
}

fn capture_start_run_handle(
    runner: &RuneScreenRunner,
) -> (Arc<Mutex<Live>>, Handle) {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed Luau root");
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
                Effect::IssueDetail(Binding {
                    action: Action::StartRun { .. },
                    ..
                })
            )
            .then_some(ctrl.clone())
        })
        .expect("StartRun control");
    let handle = guard.registry.handle(rendered.mount, &control).unwrap();
    (Arc::clone(live), handle)
}

#[test]
fn client_issue_detail_follows_dep_launches_scoped_run_once_and_returns_to_origin()
 {
    install_plugin_and_books(BTreeMap::from([
        ("alpha".to_owned(), sample_alpha_book()),
        ("beta".to_owned(), sample_beta_book()),
    ]));

    for size in [(1280.0, 800.0), (390.0, 844.0)] {
        let mut state =
            RuneShellState::from_workspace(workspace_with_projects(), size.0);
        install_issue_detail_root(&mut state);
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

        {
            let guard = live.lock().unwrap();
            let detail = &guard
                .input
                .as_ref()
                .unwrap()
                .issue_detail
                .as_ref()
                .unwrap()
                .view;
            assert!(detail.found);
            assert_eq!(detail.project, "alpha");
            assert_eq!(detail.issue, "B");
            assert_eq!(detail.launch_state, LaunchPhase::Idle);
            assert!(detail.can_launch);
            assert!(detail.can_edit);
            assert!(detail.has_triage);
            assert!(detail.has_moves);
        }

        // Follow dependency from B to A, then back to B via blocks link.
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Alpha issue A");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::issue("A")
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());

        click_label(&mut runner, "Beta issue B");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::issue("B")
        );

        // Launch scoped run once; repeated activation while pending emits 0 events.
        let (live_ref, start_handle) = capture_start_run_handle(&runner);
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Start run");
        let events = runner.state_mut().take_workspace_events();
        let [
            WorkspaceEvent::NewRun {
                project,
                issue: Some(issue),
                prompt,
                request: Some(request_id),
                ..
            },
        ] = events.as_slice()
        else {
            panic!(
                "expected exactly one WorkspaceEvent::NewRun, got {events:?}"
            );
        };
        assert_eq!(project.as_str(), "alpha");
        assert_eq!(issue, "B");
        assert_eq!(prompt, "Beta issue B");
        assert!(has_visible_text(&runner, "Starting…"));
        assert!(button_by_label(&runner, "Start run").is_none());

        // Stale StartRun handle while pending is rejected with 0 events.
        live_ref.lock().unwrap().activate(
            runner.state_mut(),
            start_handle,
            Source::Pointer,
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());

        // Failed launch shows error and Retry start; retrying emits the exact same request.
        let request_id = request_id.clone();
        runner.state_mut().apply_host_update(
            &HostUpdate::LaunchFailed {
                request: request_id.clone(),
                error: "Agent unavailable".into(),
            },
            10,
        );
        runner.invalidate();
        runner.settle();
        assert!(has_visible_text(&runner, "Agent unavailable"));
        assert!(button_by_label(&runner, "Retry start").is_some());

        click_label(&mut runner, "Retry start");
        let retry_events = runner.state_mut().take_workspace_events();
        assert_eq!(retry_events.len(), 1);
        assert!(matches!(
            &retry_events[0],
            WorkspaceEvent::NewRun {
                project,
                issue: Some(issue),
                request: Some(req),
                ..
            } if project.as_str() == "alpha" && issue == "B" && req == &request_id
        ));

        // Back preserves the originating Issues route (List, column, filters).
        click_label(&mut runner, "← Issues");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Issues {
                view: IssuesView::List,
                column: Some("in_progress".into()),
                filters: BTreeSet::from(["p0".into()]),
            }
        );
    }
}

#[test]
fn client_issue_detail_rejects_removed_issue_project_switch_and_late_other_issue_result()
 {
    install_plugin_and_books(BTreeMap::from([
        ("alpha".to_owned(), sample_alpha_book()),
        ("beta".to_owned(), sample_beta_book()),
    ]));

    let mut state =
        RuneShellState::from_workspace(workspace_with_projects(), 1280.0);
    // Seed a real composer draft on NewRun to confirm failed issue launch never clears it.
    state.navigate_workspace(Route::NewRun);
    let draft_key = state
        .with_workspace(|ws| ws.composer_draft_key())
        .expect("new run draft key");
    state.set_composer_text("Keep this composer draft");
    state.navigate_workspace(Route::issue("B"));
    install_issue_detail_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));
    runner.settle();

    // Follow dep to A, start a run on A, then return to B.
    click_label(&mut runner, "Alpha issue A");
    runner.state_mut().take_workspace_events();
    click_label(&mut runner, "Start run");
    let a_events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::NewRun {
            issue: Some(a_issue),
            request: Some(a_request),
            ..
        },
    ] = a_events.as_slice()
    else {
        panic!("expected one NewRun for A: {a_events:?}");
    };
    assert_eq!(a_issue, "A");
    let a_request = a_request.clone();

    click_label(&mut runner, "Beta issue B");
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::issue("B")
    );

    // Late failure for A arrives while viewing B -> does not pollute B or clear composer draft.
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: a_request,
            error: "Late A failure".into(),
        },
        20,
    );
    runner.invalidate();
    runner.settle();
    assert!(!has_visible_text(&runner, "Late A failure"));
    assert!(button_by_label(&runner, "Start run").is_some());
    assert_eq!(
        runner.state().with_workspace(|ws| {
            ws.composer_draft_at(&draft_key)
                .and_then(|d| d.as_str())
                .map(str::to_owned)
        }),
        Some("Keep this composer draft".to_owned())
    );

    // Capture StartRun handle for alpha/B, then switch to project beta (which also has issue "B").
    let (live_ref, alpha_b_handle) = capture_start_run_handle(&runner);
    runner
        .state_mut()
        .apply(crate::ShellAction::SelectProject("beta".into()));
    runner.state_mut().navigate_workspace(Route::issue("B"));
    runner.invalidate();
    runner.settle();
    assert!(has_visible_text(&runner, "Beta project issue B"));

    // Activating the stale alpha/B handle on beta/B must be refused with 0 events.
    runner.state_mut().take_workspace_events();
    live_ref.lock().unwrap().activate(
        runner.state_mut(),
        alpha_b_handle,
        Source::Pointer,
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Capture beta/B handle, then remove issue B from beta's book -> stale handle refused, Start run hidden.
    let (live_ref, beta_b_handle) = capture_start_run_handle(&runner);
    {
        let mut books = TEST_BOOKS.lock().unwrap();
        books.get_mut("beta").unwrap().issues.clear();
    }
    runner.invalidate();
    runner.settle();
    assert!(button_by_label(&runner, "Start run").is_none());
    assert!(has_visible_text(
        &runner,
        "This issue is no longer available in this project."
    ));

    runner.state_mut().take_workspace_events();
    live_ref.lock().unwrap().activate(
        runner.state_mut(),
        beta_b_handle,
        Source::Pointer,
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert_eq!(
        runner.state().with_workspace(|ws| {
            ws.composer_draft_at(&draft_key)
                .and_then(|d| d.as_str())
                .map(str::to_owned)
        }),
        Some("Keep this composer draft".to_owned())
    );
}
