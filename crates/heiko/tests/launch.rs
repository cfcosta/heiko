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

pub(crate) fn new_run(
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

/// What the host told interfaces within `wait`.
pub(crate) fn updates(
    host: &Host,
    channels: &mut HostChannels,
    wait: Duration,
) -> Vec<HostUpdate> {
    let mut seen = Vec::new();
    host.block_on(async {
        let deadline = tokio::time::Instant::now() + wait;
        while let Ok(Some((out, _))) =
            tokio::time::timeout_at(deadline, channels.updates_rx.recv()).await
        {
            if let HostOut::Update(update) = out {
                seen.push(update);
            }
        }
    });
    seen
}

/// The requests of the runs started in `updates`.
pub(crate) fn started(updates: &[HostUpdate]) -> Vec<RequestId> {
    let mut started: Vec<RequestId> = updates
        .iter()
        .filter_map(|update| match update {
            HostUpdate::Launched { request, .. } => Some(*request),
            _ => None,
        })
        .collect();
    started.sort();
    started
}

#[test]
fn the_same_launch_sent_twice_starts_one_run() {
    let (host, mut channels, project) = driven(4);
    let first = RequestId::fresh();
    let second = RequestId::fresh();
    channels.events_tx.send(new_run(&project, first, None));
    channels.events_tx.send(new_run(&project, first, None));
    channels.events_tx.send(new_run(&project, second, None));
    let seen = updates(&host, &mut channels, Duration::from_secs(5));
    let mut expected = [first, second];
    expected.sort();
    assert_eq!(started(&seen), expected, "{seen:#?}");
    host.cancel_all();
    host.detach();
}

#[test]
fn a_rejected_launch_is_answered_by_request_and_can_be_retried() {
    let (host, mut channels, project) = driven(2);
    let failed = RequestId::fresh();
    let nowhere = heiko_ui_plugin::agents::AgentId::allocate().scope();
    channels.events_tx.send(new_run(&nowhere, failed, None));
    let seen = updates(&host, &mut channels, Duration::from_secs(3));
    assert!(
        seen.iter().any(|u| matches!(
            u,
            HostUpdate::LaunchFailed { request, .. } if *request == failed
        )),
        "{seen:#?}"
    );
    assert!(started(&seen).is_empty());
    // The failure freed the request: sent again, it starts (here, in a
    // project there is).
    channels.events_tx.send(new_run(&project, failed, None));
    let seen = updates(&host, &mut channels, Duration::from_secs(5));
    assert_eq!(started(&seen), [failed], "{seen:#?}");
    host.cancel_all();
    host.detach();
}

#[test]
fn a_launch_on_another_projects_issue_is_rejected_not_bound() {
    let (host, mut channels, project) = driven(1);
    let failed = RequestId::fresh();
    channels
        .events_tx
        .send(new_run(&project, failed, Some("is-elsewhere")));
    let seen = updates(&host, &mut channels, Duration::from_secs(3));
    assert!(started(&seen).is_empty(), "{seen:#?}");
    assert!(
        seen.iter().any(|u| matches!(
            u,
            HostUpdate::LaunchFailed { request, error }
                if *request == failed && error.contains("is-elsewhere")
        )),
        "{seen:#?}"
    );
    host.cancel_all();
    host.detach();
}
