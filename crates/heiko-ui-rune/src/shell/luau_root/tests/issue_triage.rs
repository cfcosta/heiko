use std::sync::{LazyLock, Mutex};

use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::issue_triage::{Action, Binding, FeedbackTone};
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
        MoveAnswer,
        ProposedMove,
    },
};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde_json::{Value, json};

use super::*;

const ISSUE_TRIAGE_ROOT: &str = r#"
local ui = require("heiko").ui
local issue_triage = require("issue-triage")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.issue_triage then
        return issue_triage.render(window.issue_triage, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const PLUGIN_NAME: &str = "test-client-issue-triage";

static TEST_BOOKS: LazyLock<Mutex<BTreeMap<String, IssueBook>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

struct TestIssueTriagePlugin;

impl UiPlugin for TestIssueTriagePlugin {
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
            .act_for_action(json!({ "action": action, "args": args }));
    }
}

fn install_plugin_and_books(books: BTreeMap<String, IssueBook>) {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new().with(TestIssueTriagePlugin)
    });
    *TEST_BOOKS.lock().unwrap() = books;
}

fn install_issue_triage_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), ISSUE_TRIAGE_ROOT.into()),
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

fn triage_offers(issue: &str, column: &str) -> Vec<MoveAnswer> {
    let mut offers = Vec::new();
    if column != "ready" {
        let label = match column {
            "done" => "Reopen",
            "blocked" => "Unblock",
            _ => "Back to Ready",
        };
        offers.push(MoveAnswer {
            label: label.into(),
            action: "triage".into(),
            args: json!({ "issue": issue, "to": "ready" }),
        });
    }
    if column != "blocked" && column != "done" {
        offers.push(MoveAnswer {
            label: "Block".into(),
            action: "triage".into(),
            args: json!({ "issue": issue, "to": "blocked" }),
        });
    }
    if column != "done" {
        offers.push(MoveAnswer {
            label: "Close".into(),
            action: "triage".into(),
            args: json!({ "issue": issue, "to": "done" }),
        });
    }
    offers
}

fn make_proposal(
    id: &str,
    issue: &str,
    to: &str,
    title: &str,
    line: &str,
    confirm_label: &str,
    refuse_label: &str,
) -> ProposedMove {
    ProposedMove {
        id: id.into(),
        issue: issue.into(),
        run: None,
        to: to.into(),
        title: title.into(),
        line: line.into(),
        confirm: MoveAnswer {
            label: confirm_label.into(),
            action: "confirm".into(),
            args: json!({ "move": id }),
        },
        refuse: MoveAnswer {
            label: refuse_label.into(),
            action: "refuse".into(),
            args: json!({ "move": id }),
        },
    }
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
            IssueColumn {
                id: "in_review".into(),
                title: "In review".into(),
            },
            IssueColumn {
                id: "blocked".into(),
                title: "Blocked".into(),
            },
            IssueColumn {
                id: "done".into(),
                title: "Done".into(),
            },
        ],
        issues: vec![
            IssueHead {
                id: "A".into(),
                title: "Alpha issue A".into(),
                column: "in_progress".into(),
                priority: "P2".into(),
                triage: triage_offers("A", "in_progress"),
                ..Default::default()
            },
            IssueHead {
                id: "B".into(),
                title: "Beta issue B".into(),
                column: "in_progress".into(),
                priority: "P1".into(),
                triage: triage_offers("B", "in_progress"),
                ..Default::default()
            },
        ],
        moves: vec![
            make_proposal(
                "mv-confirm",
                "B",
                "in_review",
                "Ready for review",
                "Move B to In review?",
                "Move to In review",
                "Leave in In progress",
            ),
            make_proposal(
                "mv-refuse",
                "B",
                "done",
                "Landed in alpha",
                "Move B to Done?",
                "Move to Done",
                "Keep open",
            ),
            make_proposal(
                "mv-other",
                "A",
                "done",
                "Landed A",
                "Move A to Done?",
                "Move A to Done",
                "Keep A",
            ),
        ],
        edit: Some("edit".into()),
        ..Default::default()
    }
}

fn set_issue_column(project: &str, issue_id: &str, column: &str) {
    let mut books = TEST_BOOKS.lock().unwrap();
    let book = books.get_mut(project).unwrap();
    let issue = book
        .issues
        .iter_mut()
        .find(|i| i.id == issue_id)
        .expect("issue");
    issue.column = column.into();
    issue.triage = triage_offers(issue_id, column);
}

fn remove_proposal(project: &str, move_id: &str) {
    let mut books = TEST_BOOKS.lock().unwrap();
    let book = books.get_mut(project).unwrap();
    book.moves.retain(|m| m.id != move_id);
}

fn workspace_at(issue: &str) -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([32; 16]));
    ws.apply(
        &HostUpdate::Catalog(Box::new(Catalog {
            projects: vec![Project::new("alpha", "Alpha", [])],
            ..Default::default()
        })),
        0,
    );
    ws.select_project(&"alpha".into());
    ws.navigate(Route::issue(issue));
    ws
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

fn take_single_plugin_act(runner: &mut RuneScreenRunner) -> (Value, String) {
    let events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action,
            request: Some(request),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected exactly one tracked PluginAct, got {events:?}");
    };
    assert_eq!(plugin, PLUGIN_NAME);
    (action.clone(), request.clone())
}

fn capture_confirm_handle(
    runner: &RuneScreenRunner,
    move_id: &str,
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
                Effect::IssueTriage(Binding {
                    action: Action::ConfirmProposal { move_id: id, .. },
                    ..
                }) if id == move_id
            )
            .then_some(ctrl.clone())
        })
        .expect("ConfirmProposal control");
    let handle = guard.registry.handle(rendered.mount, &control).unwrap();
    (Arc::clone(live), handle)
}

#[test]
fn client_issue_triage_manual_moves_and_proposal_decisions_desktop_and_phone() {
    for size in [(1280.0, 800.0), (390.0, 844.0)] {
        install_plugin_and_books(BTreeMap::from([(
            "alpha".to_owned(),
            sample_alpha_book(),
        )]));

        let mut state =
            RuneShellState::from_workspace(workspace_at("B"), size.0);
        install_issue_triage_root(&mut state);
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
        let live = Arc::clone(live);
        assert!(
            !runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("legacy-root-body"))
        );

        // Trusted native reason slot is mounted when Block is offered.
        assert!(
            runner.elements().iter().any(
                |el| el.key.as_deref() == Some("issue-triage-reason-input")
            )
        );

        // 1. Confirm proposal mv-confirm (moves B to in_review and removes it from moves).
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Move to In review");
        let (act, req) = take_single_plugin_act(&mut runner);
        assert_eq!(
            act,
            json!({ "action": "confirm", "args": { "move": "mv-confirm" } })
        );
        remove_proposal("alpha", "mv-confirm");
        set_issue_column("alpha", "B", "in_review");
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: PLUGIN_NAME.into(),
                request: req,
                error: None,
            },
            1,
        );
        runner.invalidate();
        runner.settle();
        assert!(has_visible_text(&runner, "Move to In review applied."));
        assert!(button_by_label(&runner, "Move to In review").is_none());

        // 2. Refuse proposal mv-refuse (removes proposal, keeps column in_review).
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Keep open");
        let (act, req) = take_single_plugin_act(&mut runner);
        assert_eq!(
            act,
            json!({ "action": "refuse", "args": { "move": "mv-refuse" } })
        );
        remove_proposal("alpha", "mv-refuse");
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: PLUGIN_NAME.into(),
                request: req,
                error: None,
            },
            2,
        );
        runner.invalidate();
        runner.settle();
        assert!(has_visible_text(&runner, "Keep open applied."));
        assert!(button_by_label(&runner, "Keep open").is_none());
        // Unrelated proposal on A stays intact in the project book.
        assert_eq!(TEST_BOOKS.lock().unwrap()["alpha"].moves.len(), 1);
        assert_eq!(TEST_BOOKS.lock().unwrap()["alpha"].moves[0].id, "mv-other");

        // 3. Manual move to Ready.
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Back to Ready");
        let (act, req) = take_single_plugin_act(&mut runner);
        assert_eq!(
            act,
            json!({ "action": "triage", "args": { "issue": "B", "to": "ready" } })
        );
        set_issue_column("alpha", "B", "ready");
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: PLUGIN_NAME.into(),
                request: req,
                error: None,
            },
            3,
        );
        runner.invalidate();
        runner.settle();
        assert!(has_visible_text(&runner, "Back to Ready applied."));

        // 4. Manual move to Blocked with reason from native slot.
        let reason_key =
            crate::shell::luau_root::issue_triage::reason_input_key(
                "alpha", "B",
            );
        runner.state_mut().plugin_inputs.insert(
            reason_key.clone(),
            rune::TextEdit::new("Waiting on upstream spec"),
        );
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Block");
        let (act, req) = take_single_plugin_act(&mut runner);
        assert_eq!(
            act,
            json!({
                "action": "triage",
                "args": {
                    "issue": "B",
                    "to": "blocked",
                    "reason": "Waiting on upstream spec"
                }
            })
        );
        set_issue_column("alpha", "B", "blocked");
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: PLUGIN_NAME.into(),
                request: req,
                error: None,
            },
            4,
        );
        runner.invalidate();
        runner.settle();
        assert!(has_visible_text(&runner, "Block applied."));
        assert!(!runner.state().plugin_inputs.contains_key(&reason_key));

        // 5. Manual move to Done.
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Close");
        let (act, req) = take_single_plugin_act(&mut runner);
        assert_eq!(
            act,
            json!({ "action": "triage", "args": { "issue": "B", "to": "done" } })
        );
        set_issue_column("alpha", "B", "done");
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: PLUGIN_NAME.into(),
                request: req,
                error: None,
            },
            5,
        );
        runner.invalidate();
        runner.settle();
        assert!(has_visible_text(&runner, "Close applied."));

        // 6. Manual return to Ready (Reopen).
        runner.state_mut().take_workspace_events();
        click_label(&mut runner, "Reopen");
        let (act, req) = take_single_plugin_act(&mut runner);
        assert_eq!(
            act,
            json!({ "action": "triage", "args": { "issue": "B", "to": "ready" } })
        );
        set_issue_column("alpha", "B", "ready");
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: PLUGIN_NAME.into(),
                request: req,
                error: None,
            },
            6,
        );
        runner.invalidate();
        runner.settle();
        assert!(has_visible_text(&runner, "Reopen applied."));

        let guard = live.lock().unwrap();
        let view = &guard
            .input
            .as_ref()
            .unwrap()
            .issue_triage
            .as_ref()
            .unwrap()
            .view;
        assert_eq!(view.current_column, "ready");
        assert_eq!(
            view.feedback.as_ref().map(|f| f.tone),
            Some(FeedbackTone::Good)
        );
    }
}

#[test]
fn client_issue_triage_rejects_replaced_proposal_and_stale_other_issue_success()
{
    install_plugin_and_books(BTreeMap::from([(
        "alpha".to_owned(),
        sample_alpha_book(),
    )]));

    let mut state = RuneShellState::from_workspace(workspace_at("B"), 1280.0);
    install_issue_triage_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));
    runner.settle();

    // Capture ConfirmProposal handle for mv-confirm while card is open.
    let (live_ref, stale_confirm) =
        capture_confirm_handle(&runner, "mv-confirm");

    // Replace mv-confirm with a new proposal (different id and target) in the provider.
    {
        let mut books = TEST_BOOKS.lock().unwrap();
        let moves = &mut books.get_mut("alpha").unwrap().moves;
        moves.retain(|m| m.id != "mv-confirm");
        moves.push(make_proposal(
            "mv-replacement",
            "B",
            "blocked",
            "Blocked by CI",
            "Move B to Blocked?",
            "Move to Blocked",
            "Keep running",
        ));
    }

    // Activating the stale handle must NOT apply to the replacement proposal.
    runner.state_mut().take_workspace_events();
    live_ref.lock().unwrap().activate(
        runner.state_mut(),
        stale_confirm,
        Source::Pointer,
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    runner.invalidate();
    runner.settle();
    assert!(button_by_label(&runner, "Move to Blocked").is_some());

    // Even if replaced with the SAME id ("mv-replacement") but a different target, stale handle is rejected.
    let (live_ref, same_id_stale) =
        capture_confirm_handle(&runner, "mv-replacement");
    {
        let mut books = TEST_BOOKS.lock().unwrap();
        let moves = &mut books.get_mut("alpha").unwrap().moves;
        let prop = moves.iter_mut().find(|m| m.id == "mv-replacement").unwrap();
        prop.to = "done".into();
        prop.title = "Different proposal with same id".into();
    }
    runner.state_mut().take_workspace_events();
    live_ref.lock().unwrap().activate(
        runner.state_mut(),
        same_id_stale,
        Source::Pointer,
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Navigate to issue A and dispatch a move so we have an in-flight request for another issue.
    runner.state_mut().navigate_workspace(Route::issue("A"));
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();
    click_label(&mut runner, "Close");
    let (_, req_a) = take_single_plugin_act(&mut runner);

    // Return to issue B, enter a block reason, click Block, then reject B's request.
    runner.state_mut().navigate_workspace(Route::issue("B"));
    runner.invalidate();
    runner.settle();
    let reason_key =
        crate::shell::luau_root::issue_triage::reason_input_key("alpha", "B");
    runner.state_mut().plugin_inputs.insert(
        reason_key.clone(),
        rune::TextEdit::new("Needs schema approval"),
    );
    runner.state_mut().take_workspace_events();
    click_label(&mut runner, "Block");
    let (_, req_b) = take_single_plugin_act(&mut runner);

    runner.state_mut().apply_host_update(
        &HostUpdate::PluginActionFinished {
            plugin: PLUGIN_NAME.into(),
            request: req_b,
            error: Some("Provider rejected block transition".into()),
        },
        10,
    );
    runner.invalidate();
    runner.settle();
    assert!(has_visible_text(
        &runner,
        "Provider rejected block transition"
    ));
    // Reason buffer is preserved on failure so the person can retry.
    assert_eq!(
        runner
            .state()
            .plugin_inputs
            .get(&reason_key)
            .map(|e| e.text.as_str()),
        Some("Needs schema approval")
    );

    // Deliver stale success for issue A while viewing B -> B's failed move is NOT marked complete.
    runner.state_mut().apply_host_update(
        &HostUpdate::PluginActionFinished {
            plugin: PLUGIN_NAME.into(),
            request: req_a,
            error: None,
        },
        11,
    );
    runner.invalidate();
    runner.settle();

    assert!(has_visible_text(
        &runner,
        "Provider rejected block transition"
    ));
    assert!(!has_visible_text(&runner, "Close applied."));
    assert!(!has_visible_text(&runner, "Block applied."));
    // Unrelated proposal on A stays intact in the project book.
    assert!(
        TEST_BOOKS.lock().unwrap()["alpha"]
            .moves
            .iter()
            .any(|m| m.id == "mv-other" && m.issue == "A")
    );
}
