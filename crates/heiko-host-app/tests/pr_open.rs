//! Opening a pull request is always answered (issue #113): a screen
//! that waits on the host never waits forever.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use heiko_agent::tool::RunId;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::{Host, HostChannels, HostOut};
use heiko_ui_state::{HostCommand, WorkspaceEvent, update::HostUpdate};

use crate::common::host::host;

/// Resolve an explicit host answer. A missing answer must fail the test.
fn answer<T>(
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

#[test]
fn opening_a_run_with_no_prepared_draft_is_answered_as_failed() {
    let (host, events) = host(ScriptedModel::new());
    let (host, mut channels) = host.drive(events);
    let run = RunId("no-such-run".into());
    use heiko_ui_state::pull_request::{DraftId, Publish};
    channels
        .events_tx
        .send(WorkspaceEvent::Command(HostCommand::Publish {
            run: run.clone(),
            request: Publish::Bookmark(DraftId::fresh()),
        }));
    let answered = answer(&host, &mut channels, |update| match update {
        HostUpdate::ShipFailed { run, .. } => Some(run),
        _ => None,
    });
    assert_eq!(answered, run);
    host.detach();
}
