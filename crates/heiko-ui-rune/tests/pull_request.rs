//! Review & ship shows every pull request in full, opens what it shows
//! (issue #104), and asks once per answer (issue #113).

use heiko_agent::{event::StopReason, tool::RunId};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    pull_request::{
        Checks,
        PrDraftEdit,
        PrState,
        PullRequest,
        RepoPullRequest,
        Review,
        Revisions,
    },
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};

use crate::common::{
    apply_update,
    button_by_label,
    click_label,
    has_key,
    has_live_text,
    install_default_root,
    text_of,
    type_str,
};

const BODY: &str = "Retries 429s.\n\nHonors Retry-After, capped at a minute.";
const WEB_BODY: &str = "Shows the wait.\n\nNo retry button while it waits.";

fn run() -> RunId {
    RunId("retry-after".into())
}

fn screen() -> RuneScreenRunner {
    let pr = PullRequest {
        repo: "org/api".into(),
        head: "heiko/retry-after".into(),
        base: "main".into(),
        title: "Honor Retry-After".into(),
        body: BODY.into(),
        draft: true,
        keep_pushing: true,
        revisions: Revisions {
            revision: Some("rev-api".into()),
            ..Revisions::default()
        },
        siblings: vec![RepoPullRequest {
            repo: "org/web".into(),
            head: "heiko/retry-after".into(),
            base: "release".into(),
            title: "Show the retry wait".into(),
            body: WEB_BODY.into(),
            revisions: Revisions {
                revision: Some("rev-web".into()),
                ..Revisions::default()
            },
            ..RepoPullRequest::default()
        }],
        ..PullRequest::default()
    };
    let mut run_view =
        RunView::new(run(), "Honor Retry-After", "coder", "test");
    run_view.status = RunStatus::Finished(StopReason::Stop);
    run_view.heads.insert("org/api".into(), "rev-api".into());
    run_view.heads.insert("org/web".into(), "rev-web".into());
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
    ws.apply(&HostUpdate::Run(Box::new(run_view)), 1);
    ws.apply(
        &HostUpdate::PullRequest {
            run: run(),
            pr: Box::new(pr),
        },
        1,
    );
    ws.navigate(Route::PullRequest(run()));
    let mut state = RuneShellState::from_workspace(ws, 1440.0);
    install_default_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 1400.0));
    runner.state_mut().take_workspace_events();
    runner
}

fn creates(runner: &mut RuneScreenRunner) -> Vec<WorkspaceEvent> {
    runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter(|e| matches!(e, WorkspaceEvent::CreatePullRequest { .. }))
        .collect()
}

fn host(runner: &mut RuneScreenRunner, state: PrState, now: u64) {
    apply_update(
        runner,
        &HostUpdate::PullRequestState { run: run(), state },
        now,
    );
}

#[test]
fn every_repo_shows_its_whole_draft_and_an_edit_reaches_only_its_repo() {
    let mut runner = screen();
    assert!(has_live_text(
        &runner,
        "org/web (heiko/retry-after -> release)"
    ));
    for (repo, body) in [("org/api", BODY), ("org/web", WEB_BODY)] {
        assert_eq!(
            text_of(&runner, &format!("pr-body-{repo}")).as_deref(),
            Some(body),
            "{repo} shows its whole description"
        );
    }

    runner.click("pr-body-org/web").expect("description field");
    type_str(&mut runner, " Screenshots.");
    let shown = runner
        .state()
        .with_workspace(|ws| ws.pull_request_text(&run(), "org/web"))
        .expect("web draft");
    assert!(shown.1.contains("Screenshots."), "{shown:?}");

    click_label(&mut runner, "Open pull request");
    let sent = creates(&mut runner);
    let [
        WorkspaceEvent::CreatePullRequest {
            title,
            body,
            sibling_edits,
            ..
        },
    ] = sent.as_slice()
    else {
        panic!("one request: {sent:?}");
    };
    assert_eq!((title.as_str(), body.as_str()), ("Honor Retry-After", BODY));
    assert_eq!(
        sibling_edits,
        &[PrDraftEdit {
            repo: "org/web".into(),
            title: shown.0,
            body: shown.1,
        }]
    );
}

#[test]
fn opening_shows_at_once_and_a_second_click_sends_nothing() {
    let mut runner = screen();
    click_label(&mut runner, "Open pull request");
    assert_eq!(creates(&mut runner).len(), 1);
    assert!(has_live_text(&runner, "Opening"));
    assert!(
        button_by_label(&runner, "Open pull request").is_none(),
        "no second button"
    );
    assert!(creates(&mut runner).is_empty());
    assert!(
        !has_key(&runner, "pr-body-org/api")
            || text_of(&runner, "pr-body-org/api").as_deref() == Some(BODY),
        "the texts stay shown, not editable"
    );

    // The host acknowledges late, then fails: writing again is offered.
    host(&mut runner, PrState::Creating, 2);
    assert!(creates(&mut runner).is_empty());
    assert!(button_by_label(&runner, "Open pull request").is_none());
    host(&mut runner, PrState::Failed("push rejected".into()), 3);
    assert!(has_live_text(&runner, "Failed"));
    assert!(button_by_label(&runner, "Write again").is_some());

    // It opens: the result shows, and nothing opens it again.
    host(
        &mut runner,
        PrState::Opened {
            number: 12,
            url: "https://example.test/12".into(),
            checks: Checks::Running,
            review: Review::None,
            mergeable: true,
        },
        4,
    );
    assert!(button_by_label(&runner, "Open on GitHub").is_some());
    assert!(button_by_label(&runner, "Open pull request").is_none());
}
