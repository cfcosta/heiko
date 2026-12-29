//! One session reviews one exact draft, including local edits.

use heiko_agent::{event::StopReason, tool::RunId};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    pull_request::{
        ChangeReview,
        Checks,
        DraftId,
        Opened,
        PrState,
        Proposal,
        Publish,
        PullRequest,
        Review,
    },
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
    has_text_substr,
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
    click_label(&mut runner, "Turn off auto-push");
    apply_update(&mut runner, &review(ChangeReview::Draft(first)), 2);
    assert!(text_of(&runner, "pr-title").unwrap().contains("edited"));
    assert!(button_by_label(&runner, "Turn on auto-push").is_some());
    let second = draft();
    apply_update(&mut runner, &review(ChangeReview::Draft(second.clone())), 3);
    assert_eq!(text_of(&runner, "pr-title").unwrap(), second.title);
    assert!(button_by_label(&runner, "Turn off auto-push").is_some());
    click_label(&mut runner, "Open pull request");
    assert!(
        matches!(creates(&mut runner).as_slice(),[WorkspaceEvent::Command(HostCommand::Publish{request:Publish::Open(sub),..})] if sub.id==second.id && sub.title==second.title && sub.keep_pushing)
    );
}

#[test]
fn auto_push_is_a_local_choice_until_opening_the_visible_draft() {
    for start in [true, false] {
        let mut proposal = draft();
        proposal.keep_pushing = start;
        let mut runner = screen(proposal.clone());
        if !start {
            runner.resize(390., 844.);
        }
        let (before, after) = if start {
            ("Turn off auto-push", "Turn on auto-push")
        } else {
            ("Turn on auto-push", "Turn off auto-push")
        };
        click_label(&mut runner, before);
        assert!(creates(&mut runner).is_empty());
        assert!(has_text_substr(
            &runner,
            if start {
                "Later commits stay local"
            } else {
                "Later commits push automatically"
            }
        ));
        runner.click("pr-body").unwrap();
        type_str(&mut runner, " Details.");
        assert!(button_by_label(&runner, after).is_some());
        click_label(&mut runner, "Open pull request");
        let sent = creates(&mut runner);
        let [
            WorkspaceEvent::Command(HostCommand::Publish {
                request: Publish::Open(submission),
                ..
            }),
        ] = sent.as_slice()
        else {
            panic!("{sent:?}")
        };
        assert_eq!(submission.id, proposal.id);
        assert_eq!(submission.keep_pushing, !start);
        assert!(submission.body.contains("Details."));
        assert!(!has_key(&runner, "ship-auto-push"));
    }
}

fn click_before_redraw(
    runner: &mut RuneScreenRunner,
    label: &str,
    update: HostUpdate,
) {
    let [x, y, w, h] = button_by_label(runner, label).unwrap().rect;
    runner.state_mut().apply_host_update(&update, 3);
    runner.click_xy(x + w / 2., y + h / 2.);
    assert!(creates(runner).is_empty(), "stale {label}");
    runner.invalidate();
    runner.settle();
}

#[test]
fn push_update_requires_the_reviewed_head_and_local_revision() {
    let mut proposal = draft();
    proposal.keep_pushing = false;
    proposal
        .commits
        .push(heiko_ui_state::pull_request::PrCommit {
            title: "Honor Retry-After".into(),
            added: 3,
            removed: 1,
        });
    let mut runner = screen(proposal.clone());
    runner.resize(390., 844.);
    let mut pull = PullRequest {
        revision: proposal.revision.clone(),
        proposal,
        pull: Opened {
            number: 42_u64.try_into().unwrap(),
            url: "https://github.com/org/api/pull/42".into(),
        },
        pushed: "reviewed-a".into(),
        head: "reviewed-a".into(),
        state: PrState::Open {
            draft: true,
            checks: Checks::Running,
            review: Review::Pending,
            mergeable: false,
            checks_on: None,
            push_error: None,
        },
    };
    apply_update(&mut runner, &review(ChangeReview::Pull(pull.clone())), 1);
    assert!(!has_key(&runner, "ship-auto-push"));
    assert!(!has_key(&runner, "ship-update"));
    let revision = |id: &str| HostUpdate::Revision {
        run: run(),
        revision: Some(id.to_owned()),
    };
    apply_update(&mut runner, &revision("local-version-a"), 2);
    assert!(has_text_substr(&runner, "Original commits · 1"));
    assert!(has_text_substr(&runner, "Local revision local-version-a"));
    click_before_redraw(
        &mut runner,
        "Push update",
        revision("local-version-b"),
    );
    pull.head = "reviewed-b".into();
    assert!(has_text_substr(&runner, "Local revision local-version-b"));
    let still_open = review(ChangeReview::Pull(pull.clone()));
    click_before_redraw(&mut runner, "Push update", still_open.clone());

    click_label(&mut runner, "Push update");
    let sent = creates(&mut runner);
    let [WorkspaceEvent::Command(HostCommand::Publish { request, .. })] =
        sent.as_slice()
    else {
        panic!("{sent:?}")
    };
    assert_eq!(
        *request,
        Publish::Update {
            id: pull.proposal.id,
            head: pull.head.clone(),
            revision: "local-version-b".into(),
        }
    );
    apply_update(&mut runner, &still_open, 4);
    assert!(has_live_text(&runner, "Pushing update"));
    assert!(!has_key(&runner, "ship-update"));
    pull.revision = "local-version-b".into();
    apply_update(&mut runner, &review(ChangeReview::Pull(pull)), 5);
    assert!(!has_live_text(&runner, "Pushing update"));
    assert!(!has_text_substr(&runner, "has not been pushed"));
    assert!(!has_key(&runner, "ship-update"));
}
