//! Opening a pull request is always answered (issue #113): a screen
//! that waits on the host never waits forever.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use heiko_agent::tool::RunId;
use heiko_ui_state::{HostCommand, WorkspaceEvent, update::HostUpdate};

use crate::launch::{answer, driven};

#[test]
fn opening_a_run_with_no_prepared_draft_is_answered_as_failed() {
    let (host, mut channels, _project) = driven(0);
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
