//! New run launches through the rendered shell: pending rows, request
//! correlation across two clients (issue #102).

use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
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
            .map(|p| {
                Repo::new(format!("org/{p}"), format!("/tmp/{p}"))
                    .in_project(*p)
            })
            .collect(),
        projects: ["heiko", "docbert"]
            .iter()
            .map(|p| Project::new(*p, *p, [RepoId(format!("org/{p}"))]))
            .collect(),
        ..Catalog::default()
    }
}

pub(crate) fn client(byte: u8) -> RuneScreenRunner {
    make_workspace_runner(byte, DESKTOP, &catalog(), Route::NewRun)
}

/// Submits `prompt` from the composer and answers the launch's request.
pub(crate) fn submit(runner: &mut RuneScreenRunner, prompt: &str) -> String {
    runner.set_composer(prompt);
    runner.click("composer-submit").expect("composer submit");
    let events = runner.state_mut().take_workspace_events();
    let launches = events
        .iter()
        .filter(|event| matches!(event, WorkspaceEvent::NewRun { .. }))
        .collect::<Vec<_>>();
    let [
        WorkspaceEvent::NewRun {
            request: Some(request),
            prompt: sent,
            ..
        },
    ] = launches.as_slice()
    else {
        panic!("expected one correlated NewRun per submit: {events:?}");
    };
    assert_eq!(sent, prompt);
    request.clone()
}

pub(crate) fn started(
    id: &str,
    project: &str,
    request: Option<&str>,
) -> HostUpdate {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "model");
    run.project = ProjectId::from(project);
    run.checkout = Some(RepoId(format!("org/{project}")));
    HostUpdate::started(run, request.map(str::to_owned))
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
    for update in [
        started("run-b", "heiko", Some(&rb)),
        started("run-c", "heiko", None),
    ] {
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
    let update = started("run-a", "heiko", Some(&ra));
    a.state_mut().apply_host_update(&update, 11);
    b.state_mut().apply_host_update(&update, 11);
    a.invalidate();
    a.settle();
    assert_eq!(route(&a), Route::Run(RunId("run-a".into())));
    assert_eq!(route(&b), Route::Run(RunId("run-b".into())));
    assert!(a.state().with_workspace(|ws| ws.launches.is_empty()));
}

#[test]
fn a_reply_after_switching_projects_does_not_steal_focus() {
    let mut a = client(1);
    let ra = submit(&mut a, "prompt A");
    a.state_mut().update_workspace(|ws| {
        ((), ws.select_project(&ProjectId::from("docbert")))
    });
    a.state_mut().navigate_workspace(Route::NewRun);
    a.invalidate();
    a.settle();
    assert!(
        !has_live_text(&a, "prompt A"),
        "heiko's launch is not shown on docbert's New run"
    );
    a.state_mut()
        .apply_host_update(&started("run-a", "heiko", Some(&ra)), 10);
    assert_eq!(route(&a), Route::NewRun);
}

fn failed(request: &str) -> HostUpdate {
    HostUpdate::LaunchFailed {
        request: request.to_owned(),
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
            [WorkspaceEvent::NewRun { request: Some(r), prompt, images, .. }]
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
    let target = a.state().composer_media_capture_target().unwrap();
    a.state_mut().reset_composer_media();
    assert_eq!(a.state().active_composer_image_count(), 0);
    assert_eq!(
        a.state_mut()
            .composer_media_complete_paste(target.0, target.1, target.2, None),
        Err("stale_target")
    );
    assert!(!has_live_text(&a, "prompt A"));
}

#[test]
fn a_successful_launch_consumes_the_draft_once() {
    let mut a = client(1);
    let ra = submit(&mut a, "prompt A");
    a.state_mut()
        .apply_host_update(&started("run-a", "heiko", Some(&ra)), 10);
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
fn an_issue_picked_for_one_project_is_not_sent_from_another() {
    let mut a = client(1);
    a.state_mut()
        .apply(heiko_ui_rune::ShellAction::SelectIssue(Some(
            "is-14cd".into(),
        )));
    a.settle();
    assert_eq!(issue_label(&a).as_deref(), Some("is-14cd"));

    a.state_mut().update_workspace(|ws| {
        ((), ws.select_project(&ProjectId::from("docbert")))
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
            WorkspaceEvent::NewRun { project, issue: None, .. }
                if project.as_str() == "docbert"
        )),
        "{events:?}"
    );

    a.state_mut().update_workspace(|ws| {
        ((), ws.select_project(&ProjectId::from("heiko")))
    });
    a.state_mut().navigate_workspace(Route::NewRun);
    a.settle();
    assert_eq!(issue_label(&a).as_deref(), Some("is-14cd"));
}

#[test]
fn onboarding_first_run_waits_for_and_starts_in_the_new_project() {
    use heiko_ui_state::{
        setup::{CloneState, RepoClone, SetupStep, SetupUpdate},
        workspace::AddTo,
    };
    let clone = |state: CloneState, ready: bool| {
        HostUpdate::Setup(SetupUpdate::Clone(RepoClone {
            name: "org/web".into(),
            state,
            id: ready.then(|| RepoId("org/web".to_owned())),
        }))
    };
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([4; 16]));
    ws.apply(&HostUpdate::Catalog(Box::new(catalog())), 1);
    ws.adding_to = AddTo::New("fresh".into());
    ws.apply(
        &clone(
            CloneState::Cloning {
                share: 0.1,
                detail: "objects".into(),
            },
            false,
        ),
        2,
    );
    ws.navigate(Route::Setup(SetupStep::Ready));
    let mut state = RuneShellState::from_workspace(ws, 1440.0);
    install_default_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.state_mut().take_workspace_events();
    // Typed, as the field does.
    runner
        .state_mut()
        .synced_edit_mut(heiko_ui_rune::SyncedField::SetupFirstTask)
        .edit = rune::TextEdit::new("Add a health check".to_owned()).into();
    runner.invalidate();
    runner.settle();
    click_label(&mut runner, "Start run");
    let events = runner.state_mut().take_workspace_events();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, WorkspaceEvent::NewRun { .. })),
        "nothing starts in heiko while fresh clones: {events:?}"
    );
    assert!(has_text_substr(&runner, "finishes cloning"));
    assert_eq!(
        runner
            .state()
            .synced_edit(heiko_ui_rune::SyncedField::SetupFirstTask)
            .text(),
        "Add a health check"
    );

    // The clone fails, then a retry clones it, then the catalog lists it.
    runner
        .state_mut()
        .apply_host_update(&clone(CloneState::Failed("net".into()), false), 3);
    runner.invalidate();
    runner.settle();
    assert!(has_text_substr(&runner, "did not clone"));
    runner
        .state_mut()
        .apply_host_update(&clone(CloneState::Ready, true), 4);
    let mut listed = catalog();
    listed
        .repos
        .push(Repo::new("org/web", "/tmp/web").in_project("p-fresh"));
    listed.projects.push(Project::new(
        "p-fresh",
        "fresh",
        [RepoId("org/web".to_owned())],
    ));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Catalog(Box::new(listed)), 5);
    let events = runner.state_mut().take_workspace_events();
    let sent: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            WorkspaceEvent::NewRun {
                project, prompt, ..
            } => Some((project.as_str().to_owned(), prompt.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        [("p-fresh".to_owned(), "Add a health check".to_owned())]
    );
    assert_eq!(route(&runner), Route::NewRun);
}

#[test]
fn a_checkout_is_explicit_on_desktop_and_phone_and_used_only_once() {
    for size in [DESKTOP, (390.0, 844.0)] {
        let mut runner =
            make_workspace_runner(1, size, &catalog(), Route::NewRun);
        runner.click("composer-checkout-picker").unwrap();
        runner.click("pick-checkout-org/docbert").unwrap();
        runner.set_composer("one change");
        runner.click("composer-submit").unwrap();
        let sent = runner.state_mut().take_workspace_events();
        assert!(sent.iter().any(|ev| matches!(ev, WorkspaceEvent::NewRun{checkout:Some(id),..} if id.0=="org/docbert")), "{sent:?}");
        let request = sent
            .iter()
            .find_map(|ev| match ev {
                WorkspaceEvent::NewRun { request, .. } => request.as_deref(),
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
                WorkspaceEvent::NewRun { checkout: None, .. }
            )),
            "{sent:?}"
        );
    }
}
