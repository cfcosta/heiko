//! New run launches through the rendered shell: pending rows, request
//! correlation across two clients (issue #102).

use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{OwnerId, RepoId};
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    RequestId,
    catalog::{Catalog, OwnerCatalog, Repo},
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::{HostCommand, WorkspaceEvent, headless::HeadlessWorkspace},
};

use crate::common::{
    DESKTOP,
    button_by_label,
    click_label,
    has_live_text,
    has_text_substr,
    install_default_root,
    make_workspace_runner,
    route,
};

pub(crate) fn catalog() -> Catalog {
    Catalog {
        repos: ["heiko", "docbert"]
            .iter()
            .map(|p| Repo::new(format!("org/{p}"), format!("/tmp/{p}")))
            .collect(),
        owners: Some(OwnerCatalog::new([
            (heiko_ui_plugin::OwnerId::Personal, "heiko"),
            (
                "agent-0199b283-f06a-722b-8c75-476700ee1001"
                    .parse()
                    .unwrap(),
                "docbert",
            ),
        ])),
        ..Catalog::default()
    }
}

pub(crate) fn client(byte: u8) -> RuneScreenRunner {
    make_workspace_runner(byte, DESKTOP, &catalog(), "personal", Route::NewRun)
}

/// Submits `prompt` from the composer and answers the launch's request.
pub(crate) fn submit(runner: &mut RuneScreenRunner, prompt: &str) -> RequestId {
    runner.set_composer(prompt);
    runner.click("composer-submit").expect("composer submit");
    let events = runner.state_mut().take_workspace_events();
    let launches = events
        .iter()
        .filter(|event| {
            matches!(event, WorkspaceEvent::Command(HostCommand::NewRun { .. }))
        })
        .collect::<Vec<_>>();
    let [
        WorkspaceEvent::Command(HostCommand::NewRun {
            request,
            prompt: sent,
            ..
        }),
    ] = launches.as_slice()
    else {
        panic!("expected one correlated NewRun per submit: {events:?}");
    };
    assert_eq!(sent, prompt);
    *request
}

pub(crate) fn started(id: &str, request: Option<&RequestId>) -> HostUpdate {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "model");
    run.checkout = Some(RepoId("org/heiko".into()));
    match request {
        Some(request) => HostUpdate::started(run, *request),
        None => HostUpdate::Run(Box::new(run)),
    }
}

#[test]
fn two_clients_open_only_their_own_runs_when_replies_cross() {
    let mut a = client(1);
    let mut b = client(2);

    let ra = submit(&mut a, "prompt A");
    a.invalidate();
    a.settle();
    assert!(
        has_live_text(&a, "prompt A") && has_live_text(&a, "Starting…"),
        "A shows its pending launch"
    );
    assert_eq!(a.state().composer_text(), "");
    let rb = submit(&mut b, "prompt B");
    assert_ne!(ra, rb);

    // B's run and a third client's run land first, on both clients.
    for update in [started("run-b", Some(&rb)), started("run-c", None)] {
        a.state_mut().apply_host_update(&update, 10);
        b.state_mut().apply_host_update(&update, 10);
    }
    a.invalidate();
    a.settle();
    assert_eq!(route(&a), Route::NewRun, "A does not open B's or C's run");
    assert!(
        has_live_text(&a, "prompt A") && has_live_text(&a, "Starting…"),
        "A still waits"
    );
    assert_eq!(route(&b), Route::Run(RunId("run-b".into())));

    // A's reply comes last.
    let update = started("run-a", Some(&ra));
    a.state_mut().apply_host_update(&update, 11);
    b.state_mut().apply_host_update(&update, 11);
    a.invalidate();
    a.settle();
    assert_eq!(route(&a), Route::Run(RunId("run-a".into())));
    assert_eq!(route(&b), Route::Run(RunId("run-b".into())));
    assert!(a.state().with_workspace(|ws| ws.launches.is_empty()));
}

#[test]
fn a_reply_after_switching_owners_does_not_steal_focus() {
    let mut a = client(1);
    let ra = submit(&mut a, "prompt A");
    a.state_mut().update_workspace(|ws| {
        (
            (),
            ws.select_owner(
                "agent-0199b283-f06a-722b-8c75-476700ee1001"
                    .parse()
                    .unwrap(),
            ),
        )
    });
    a.state_mut().navigate_workspace(Route::NewRun);
    a.invalidate();
    a.settle();
    assert!(
        !has_live_text(&a, "prompt A"),
        "heiko's launch is not shown on docbert's New run"
    );
    a.state_mut()
        .apply_host_update(&started("run-a", Some(&ra)), 10);
    assert_eq!(route(&a), Route::NewRun);
}

fn failed(request: &RequestId) -> HostUpdate {
    HostUpdate::LaunchFailed {
        request: *request,
        error: "Could not start the run".into(),
    }
}

#[test]
fn a_rejected_launch_shows_why_and_retries_or_edits_without_losing_the_prompt()
{
    let mut a = client(1);
    a.state_mut()
        .apply(heiko_ui_rune::ShellAction::AttachComposerImage(
            heiko_ui_rune::ComposerImage::from_bytes(
                "shot.png",
                "image/png",
                &[1, 2, 3],
                None,
            ),
        ));
    let ra = submit(&mut a, "prompt A");
    assert_eq!(a.state().active_composer_image_count(), 0);
    a.state_mut().apply_host_update(&failed(&ra), 10);
    a.invalidate();
    a.settle();
    assert!(has_live_text(&a, "Could not start the run"), "shows why");

    // Retry sends the same launch, text and image, once.
    click_label(&mut a, "Retry");
    let events = a.state_mut().take_workspace_events();
    assert!(
        matches!(
            events.as_slice(),
            [WorkspaceEvent::Command(HostCommand::NewRun { request:r, prompt, images, .. })]
                if *r == ra && prompt == "prompt A" && images.len() == 1
        ),
        "{events:?}"
    );
    a.invalidate();
    a.settle();
    assert!(button_by_label(&a, "Retry").is_none(), "pending again");

    // Rejected again; the person typed something newer meanwhile.
    a.state_mut().apply_host_update(&failed(&ra), 11);
    a.set_composer("newer idea");
    a.invalidate();
    a.settle();
    click_label(&mut a, "Edit");
    a.invalidate();
    a.settle();
    assert_eq!(a.state().composer_text(), "newer idea\n\nprompt A");
    assert_eq!(
        a.state().active_composer_image_count(),
        1,
        "the image is back"
    );
    a.open(Route::run_id("other"));
    assert_eq!(
        a.state().active_composer_image_count(),
        0,
        "a recovered image belongs to one draft"
    );
    a.open(Route::NewRun);
    assert_eq!(a.state().active_composer_image_count(), 1);
    a.state_mut().reset_phone_projection();
    assert_eq!(a.state().active_composer_image_count(), 0);
    assert!(!has_live_text(&a, "prompt A"));
}

#[test]
fn a_successful_launch_consumes_the_draft_once() {
    let mut a = client(1);
    let ra = submit(&mut a, "prompt A");
    a.state_mut()
        .apply_host_update(&started("run-a", Some(&ra)), 10);
    assert_eq!(route(&a), Route::Run(RunId("run-a".into())));
    a.state_mut().navigate_workspace(Route::NewRun);
    a.invalidate();
    a.settle();
    assert_eq!(a.state().composer_text(), "", "the draft stays consumed");
    assert!(!has_live_text(&a, "prompt A"));
}

fn issue_label(runner: &RuneScreenRunner) -> Option<String> {
    runner
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-issue-picker"))
        .and_then(|el| el.label)
}

#[test]
fn an_issue_picked_for_one_owner_is_not_sent_from_another() {
    let mut a = client(1);
    a.state_mut()
        .apply(heiko_ui_rune::ShellAction::SelectIssue(Some(
            "is-14cd".into(),
        )));
    a.settle();
    assert_eq!(issue_label(&a).as_deref(), Some("is-14cd"));

    a.state_mut().update_workspace(|ws| {
        (
            (),
            ws.select_owner(
                "agent-0199b283-f06a-722b-8c75-476700ee1001"
                    .parse()
                    .unwrap(),
            ),
        )
    });
    a.state_mut().navigate_workspace(Route::NewRun);
    a.settle();
    assert_eq!(issue_label(&a).as_deref(), Some("no issue"));
    a.set_composer("docbert work");
    a.click("composer-submit").expect("submit");
    let events = a.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|e| matches!(
            e,
            WorkspaceEvent::Command(HostCommand::NewRun { owner, issue: None, .. })
                if owner.to_string() == "agent-0199b283-f06a-722b-8c75-476700ee1001"
        )),
        "{events:?}"
    );

    a.state_mut()
        .update_workspace(|ws| ((), ws.select_owner(OwnerId::Personal)));
    a.state_mut().navigate_workspace(Route::NewRun);
    a.settle();
    assert_eq!(issue_label(&a).as_deref(), Some("is-14cd"));
}

#[test]
fn onboarding_returns_to_the_regular_composer_and_late_clones_never_launch() {
    use heiko_ui_state::setup::{ImportOutcome, SetupStep, SetupUpdate};
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([4; 16]));
    ws.apply(&HostUpdate::Catalog(Box::new(catalog())), 1);
    ws.start_setup(SetupStep::Repos);
    ws.setup.update(SetupUpdate::Repos(vec![
        heiko_ui_plugin::forge::ForgeRepo {
            name: "org/web".parse().unwrap(),
            branch: "main".into(),
            description: String::new(),
        },
    ]));
    ws.setup.toggle("org/web");
    let [WorkspaceEvent::Command(HostCommand::CloneRepo { request, .. })] =
        ws.clone_selected(&[])[..]
    else {
        panic!("expected a clone");
    };
    let late = HostUpdate::Setup(SetupUpdate::CloneFinished {
        request,
        result: ImportOutcome::Added,
    });
    let mut state = RuneShellState::from_workspace(ws, 1440.0);
    install_default_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.state_mut().take_workspace_events();
    runner.settle();
    assert!(has_text_substr(&runner, "Fetching…"));
    click_label(&mut runner, "Skip to app");
    runner.state_mut().apply_host_update(&late, 4);
    runner.invalidate();
    runner.settle();
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::NewRun
    );
    assert!(!runner.state_mut().take_workspace_events().iter().any(
        |e| matches!(e, WorkspaceEvent::Command(HostCommand::NewRun { .. }))
    ));
}

#[test]
fn a_checkout_is_explicit_on_desktop_and_phone_and_used_only_once() {
    for size in [DESKTOP, (390.0, 844.0)] {
        let mut runner = make_workspace_runner(
            1,
            size,
            &catalog(),
            "personal",
            Route::NewRun,
        );
        runner.click("composer-checkout-picker").unwrap();
        runner.click("pick-checkout-org/docbert").unwrap();
        runner.set_composer("one change");
        runner.click("composer-submit").unwrap();
        let sent = runner.state_mut().take_workspace_events();
        assert!(sent.iter().any(|ev| matches!(ev, WorkspaceEvent::Command(HostCommand::NewRun{checkout:Some(id),..}) if id.0=="org/docbert")), "{sent:?}");
        let request = sent
            .iter()
            .find_map(|ev| match ev {
                WorkspaceEvent::Command(HostCommand::NewRun {
                    request,
                    ..
                }) => Some(request),
                _ => None,
            })
            .unwrap();
        runner.state_mut().apply_host_update(&failed(request), 10);
        runner.invalidate();
        runner.settle();
        runner.click("composer-checkout-picker").unwrap();
        runner.click("pick-checkout-org/heiko").unwrap();
        runner.click("composer-checkout-picker").unwrap();
        runner.click("pick-checkout-none").unwrap();
        click_label(&mut runner, "Edit");
        assert_eq!(runner.state().composer_text(), "one change");
        runner.set_composer("plain chat");
        runner.click("composer-submit").unwrap();
        let sent = runner.state_mut().take_workspace_events();
        assert!(
            sent.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::Command(HostCommand::NewRun {
                    checkout: None,
                    ..
                })
            )),
            "{sent:?}"
        );
    }
}

#[test]
fn an_unavailable_checkout_requires_an_explicit_replacement_before_launch() {
    let owner = "agent-0199b283-f06a-722b-8c75-476700ee1001";
    for (size, replacement) in
        [(DESKTOP, Some("org/heiko")), ((390.0, 844.0), None)]
    {
        let mut next = catalog();
        let mut runner =
            make_workspace_runner(1, size, &next, owner, Route::NewRun);
        runner.click("composer-checkout-picker").unwrap();
        runner.click("pick-checkout-org/docbert").unwrap();
        runner.set_composer("Review private code");
        if replacement.is_some() {
            next.repos[1].hidden = true;
        } else {
            next.repos.clear();
        }
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::catalog(next), 2);
        runner.invalidate();
        runner.settle();
        assert!(has_text_substr(&runner, "Checkout unavailable"));
        runner.click("composer-submit").unwrap();
        assert_eq!(runner.state().composer_text(), "Review private code");
        let sent = runner.state_mut().take_workspace_events();
        assert!(
            !sent.iter().any(|event| matches!(
                event,
                WorkspaceEvent::Command(
                    HostCommand::NewRun { .. } | HostCommand::Say { .. }
                )
            )),
            "{sent:?}"
        );

        runner
            .click(&format!("pick-checkout-{}", replacement.unwrap_or("none")))
            .unwrap();
        runner.click("composer-submit").unwrap();
        let sent = runner.state_mut().take_workspace_events();
        assert!(sent.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Command(HostCommand::NewRun {owner: target, prompt, checkout, ..})
                if target.to_string() == owner && prompt == "Review private code"
                    && checkout.as_ref().map(|id| id.0.as_str()) == replacement
        )), "{sent:?}");
    }
}
