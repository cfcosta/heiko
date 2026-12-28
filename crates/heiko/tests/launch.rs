//! New run launches through `Host::drive`: the host echoes each launch's
//! request on the run it starts, and starts one run per request however
//! often it is sent (issue #102).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::{Host, HostChannels, HostOut};
use heiko_ui_plugin::OwnerId;
use heiko_ui_state::{
    HostCommand,
    RequestId,
    WorkspaceEvent,
    models::ModelChoice,
    update::HostUpdate,
};

use crate::common::host::host;

/// A driven host on a script of `turns` replies, with an empty project.
pub(crate) fn driven(
    turns: usize,
) -> (std::sync::Arc<Host>, HostChannels, OwnerId) {
    let llm = (0..turns).fold(ScriptedModel::new(), |llm, n| {
        llm.turn(move |t| t.text(format!("done {n}")))
    });
    let (host, events) = host(llm);
    let project = heiko_ui_plugin::OwnerId::Personal;
    let (host, channels) = host.drive(events);
    (host, channels, project)
}

fn new_run(
    project: &OwnerId,
    request: RequestId,
    issue: Option<&str>,
) -> WorkspaceEvent {
    WorkspaceEvent::Command(HostCommand::NewRun {
        checkout: None,
        prompt: "do the work".into(),
        model: ModelChoice::default(),
        project: *project,
        images: Vec::new(),
        issue: issue.map(str::to_owned),
        request,
    })
}

/// Resolve an explicit host answer. A missing answer must fail the test.
pub(crate) fn answer<T>(
    host: &Host,
    channels: &mut HostChannels,
    accept: impl Fn(HostUpdate) -> Option<T>,
) -> T {
    host.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some((out, _)) = channels.updates_rx.recv().await {
                if let HostOut::Update(update) = out
                    && let Some(result) = accept(update)
                {
                    return result;
                }
            }
            panic!("host closed before answering")
        })
        .await
        .expect("no host response")
    })
}

fn reply(
    host: &Host,
    channels: &mut HostChannels,
    event: WorkspaceEvent,
) -> Result<heiko_ui_state::view::RunView, String> {
    let WorkspaceEvent::Command(HostCommand::NewRun {
        request: expected, ..
    }) = event
    else {
        panic!("expected a launch")
    };
    channels.events_tx.send(event);
    answer(host, channels, |update| match update {
        HostUpdate::Launched { view, request } if request == expected => {
            Some(Ok(*view))
        }
        HostUpdate::LaunchFailed { error, request } if request == expected => {
            Some(Err(error))
        }
        _ => None,
    })
}

#[test]
fn same_request_recovers_one_run_while_identical_prompts_can_start_new_runs() {
    let (host, mut ui, owner) = driven(4);
    let id = RequestId::fresh();
    let first = reply(&host, &mut ui, new_run(&owner, id, None)).unwrap();
    let repeated = reply(&host, &mut ui, new_run(&owner, id, None)).unwrap();
    let second =
        reply(&host, &mut ui, new_run(&owner, RequestId::fresh(), None))
            .unwrap();
    assert_eq!(first.id, repeated.id);
    assert_ne!(first.id, second.id);
    assert_eq!(host.block_on(host.history()).unwrap().len(), 2);
    host.cancel_all();
    host.detach();
}

#[test]
fn a_rejected_launch_is_answered_by_request_and_can_be_retried() {
    let (host, mut ui, owner) = driven(2);
    let id = RequestId::fresh();
    let nowhere = heiko_ui_plugin::agents::AgentId::allocate().scope();
    assert!(reply(&host, &mut ui, new_run(&nowhere, id, None)).is_err());
    assert!(host.block_on(host.history()).unwrap().is_empty());
    let view = reply(&host, &mut ui, new_run(&owner, id, None)).unwrap();
    assert_eq!(view.project, owner);
    host.cancel_all();
    host.detach();
}

#[test]
fn another_owners_issue_cannot_start_a_run() {
    let (host, mut ui, owner) = driven(1);
    let event = new_run(&owner, RequestId::fresh(), Some("is-elsewhere"));
    let error = reply(&host, &mut ui, event).unwrap_err();
    assert!(error.contains("is-elsewhere"), "{error}");
    assert!(host.block_on(host.history()).unwrap().is_empty());
    host.detach();
}

#[test]
fn accepted_launch_is_recovered_from_the_initial_input_after_restart() {
    use heiko_agent::agent::Agent;

    use crate::common::host::{host_in, runtime, wait_until_done};
    let dir = tempfile::tempdir().unwrap();
    let boot = |model| {
        let rt = runtime();
        let store = rt
            .block_on(heiko_store_sqlite::open(dir.path().join("runs.db")))
            .unwrap();
        let (host, events) =
            host_in(dir.path(), rt, store, Agent::new(model).name("coder"));
        host.drive(events)
    };
    let request = RequestId::fresh();
    let event = || new_run(&OwnerId::Personal, request, None);
    let first = {
        let (host, mut ui) =
            boot(ScriptedModel::new().turn(|turn| turn.text("one answer")));
        let accepted = reply(&host, &mut ui, event()).unwrap();
        wait_until_done(&host, &accepted.id);
        ui.closed.cancel();
        host.detach();
        accepted.id
    };
    let model =
        ScriptedModel::new().turn(|turn| turn.text("unexpected replay"));
    let (host, mut ui) = boot(model.clone());
    let recovered = reply(&host, &mut ui, event()).unwrap();
    assert_eq!(
        recovered.id, first,
        "delivery after reconnect must recover the original session"
    );
    let other = heiko_ui_plugin::agents::AgentId::allocate().scope();
    let mut checkout = event();
    let WorkspaceEvent::Command(HostCommand::NewRun { checkout: repo, .. }) =
        &mut checkout
    else {
        unreachable!()
    };
    *repo = Some(heiko_ui_plugin::RepoId("org/unlisted".into()));
    for foreign in [new_run(&other, request, None), checkout] {
        let error = reply(&host, &mut ui, foreign).unwrap_err();
        assert!(error.contains("different workspace or checkout"), "{error}");
    }
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, first);
    assert!(
        model.requests().is_empty(),
        "an accepted request never calls the model again"
    );
    ui.closed.cancel();
    host.detach();
}
