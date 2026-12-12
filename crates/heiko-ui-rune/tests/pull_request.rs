//! Review & ship shows every pull request in full, opens what it shows
//! (issue #104), and asks once per answer (issue #113).

use heiko_agent::tool::RunId;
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
    },
    route::Route,
    update::HostUpdate,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{Key, KeyEvent, Mods};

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
        siblings: vec![RepoPullRequest {
            repo: "org/web".into(),
            head: "heiko/retry-after".into(),
            base: "release".into(),
            title: "Show the retry wait".into(),
            body: WEB_BODY.into(),
            ..RepoPullRequest::default()
        }],
        ..PullRequest::default()
    };
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
    ws.apply(
        &HostUpdate::PullRequest {
            run: run(),
            pr: Box::new(pr),
        },
        1,
    );
    ws.navigate(Route::PullRequest(run()));
    let mut runner = RuneScreenRunner::new(
        RuneShellState::from_workspace(ws, 1440.0),
        (1440.0, 1400.0),
    );
    runner.state_mut().take_workspace_events();
    runner
}

fn text_of(runner: &RuneScreenRunner, key: &str) -> Option<String> {
    runner
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .and_then(|el| el.text.or(el.label))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| el.key.as_deref() == Some(key))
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
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequestState { run: run(), state },
        now,
    );
    runner.invalidate();
    runner.settle();
}

#[test]
fn every_repo_shows_its_whole_draft_and_an_edit_reaches_only_its_repo() {
    let mut runner = screen();
    assert_eq!(
        text_of(&runner, "pr-where-org/web").as_deref(),
        Some("org/web (heiko/retry-after -> release)")
    );
    for (repo, body) in [("org/api", BODY), ("org/web", WEB_BODY)] {
        assert_eq!(
            text_of(&runner, &format!("pr-body-{repo}")).as_deref(),
            Some(body),
            "{repo} shows its whole description"
        );
    }

    runner.click("pr-body-org/web").expect("description field");
    for ch in " Screenshots.".chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    let shown = runner
        .state()
        .with_workspace(|ws| ws.pull_request_text(&run(), "org/web"))
        .expect("web draft");
    assert!(shown.1.contains("Screenshots."), "{shown:?}");

    runner.click("ship-open").expect("Open pull request");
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
    runner.click("ship-open").expect("Open pull request");
    assert_eq!(creates(&mut runner).len(), 1);
    assert_eq!(text_of(&runner, "ship-stage").as_deref(), Some("Opening"));
    assert!(runner.click("ship-open").is_err(), "no second button");
    assert!(creates(&mut runner).is_empty());
    assert!(
        !has_key(&runner, "pr-body-org/api")
            || text_of(&runner, "pr-body-org/api").as_deref() == Some(BODY),
        "the texts stay shown, not editable"
    );

    // The host acknowledges late, then fails: writing again is offered.
    host(&mut runner, PrState::Creating, 2);
    assert!(creates(&mut runner).is_empty());
    assert!(!has_key(&runner, "ship-open"));
    host(&mut runner, PrState::Failed("push rejected".into()), 3);
    assert_eq!(text_of(&runner, "ship-stage").as_deref(), Some("Failed"));
    assert!(has_key(&runner, "ship-write"));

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
    assert!(has_key(&runner, "pr-github-btn"));
    assert!(!has_key(&runner, "ship-open"));
}
