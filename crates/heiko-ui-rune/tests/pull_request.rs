//! One session reviews one exact draft, including local edits.

use heiko_agent::{event::StopReason, tool::RunId};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    pull_request::{ChangeReview, DraftId, Proposal, Publish},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::{HostCommand, WorkspaceEvent, headless::HeadlessWorkspace},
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
fn run() -> RunId {
    RunId("retry-after".into())
}

fn draft() -> Proposal {
    Proposal {
        id: DraftId::fresh(),
        repo: "org/api".parse().unwrap(),
        label: "api".into(),
        branch: "heiko/retry-after".into(),
        base: "main".into(),
        onto: "base".into(),
        title: "Honor Retry-After".into(),
        body: BODY.into(),
        draft: true,
        keep_pushing: true,
        revision: "rev-api".into(),
        summary: "".into(),
        tests: None,
        commits: vec![],
    }
}

fn screen(pr: Proposal) -> RuneScreenRunner {
    let mut run_view =
        RunView::new(run(), "Honor Retry-After", "coder", "test")
            .with_checkout(heiko_ui_plugin::RepoId("api".into()));
    run_view.status = RunStatus::Finished(StopReason::Stop);
    run_view.revision = Some(pr.revision.clone());
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
    ws.apply(&HostUpdate::Run(Box::new(run_view)), 1);
    ws.apply(&review(ChangeReview::Draft(pr)), 1);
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
        .filter(|e| {
            matches!(e, WorkspaceEvent::Command(HostCommand::Publish { .. }))
        })
        .collect()
}

fn review(change: ChangeReview) -> HostUpdate {
    HostUpdate::Review {
        run: run(),
        review: Box::new(change),
    }
}

#[test]
fn the_visible_draft_is_sent_once_and_a_retry_cannot_change_it() {
    let mut proposal = draft();
    let mut runner = screen(proposal.clone());
    assert_eq!(text_of(&runner, "pr-body").as_deref(), Some(BODY));
    runner.click("pr-body").expect("description field");
    type_str(&mut runner, " Screenshots.");
    let shown = text_of(&runner, "pr-body").unwrap();
    assert!(shown.contains("Screenshots."), "{shown:?}");
    click_label(&mut runner, "Open pull request");
    let sent = creates(&mut runner);
    let [
        WorkspaceEvent::Command(HostCommand::Publish {
            request: Publish::Open(submission),
            ..
        }),
    ] = sent.as_slice()
    else {
        panic!("one submission: {sent:?}")
    };
    assert_eq!(submission.id, proposal.id);
    assert_eq!(submission.title, proposal.title);
    assert_eq!(submission.body, shown);
    assert!(submission.draft && submission.keep_pushing);
    assert!(has_live_text(&runner, "Opening"));
    assert!(button_by_label(&runner, "Open pull request").is_none());
    assert!(!has_key(&runner, "pr-body"));

    proposal.body = shown;
    let id = proposal.id;
    apply_update(&mut runner, &review(ChangeReview::Publishing(proposal)), 2);
    assert!(button_by_label(&runner, "Resume submission").is_none());
    assert!(creates(&mut runner).is_empty());
    apply_update(
        &mut runner,
        &HostUpdate::ShipFailed {
            run: run(),
            error: "reply lost".into(),
        },
        3,
    );
    assert!(has_live_text(&runner, "reply lost"));
    assert!(!has_key(&runner, "pr-body"));
    assert!(button_by_label(&runner, "Rewrite draft").is_none());
    click_label(&mut runner, "Resume submission");
    assert!(
        matches!(creates(&mut runner).as_slice(),[WorkspaceEvent::Command(HostCommand::Publish{request:Publish::Reconcile(actual),..})] if *actual==id)
    );
}

#[test]
fn replacement_on_the_same_revision_drops_unsent_edits() {
    let first = draft();
    let mut runner = screen(first.clone());
    runner.click("pr-title").unwrap();
    type_str(&mut runner, "edited");
    apply_update(&mut runner, &review(ChangeReview::Draft(first)), 2);
    assert!(text_of(&runner, "pr-title").unwrap().contains("edited"));
    let second = draft();
    apply_update(&mut runner, &review(ChangeReview::Draft(second.clone())), 3);
    assert_eq!(text_of(&runner, "pr-title").unwrap(), second.title);
    click_label(&mut runner, "Open pull request");
    assert!(
        matches!(creates(&mut runner).as_slice(),[WorkspaceEvent::Command(HostCommand::Publish{request:Publish::Open(sub),..})] if sub.id==second.id && sub.title==second.title)
    );
}
