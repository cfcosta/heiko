//! Opening a pull request is always answered (issue #113): a screen
//! that waits on the host never waits forever.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use heiko_agent::tool::RunId;
use heiko_ui_state::{WorkspaceEvent, update::HostUpdate};

use crate::launch::{driven, updates};

#[test]
fn opening_a_run_with_no_prepared_draft_is_answered_as_failed() {
    let (host, mut channels, _project) = driven(0);
    let run = RunId("no-such-run".into());
    channels.events_tx.send(WorkspaceEvent::CreatePullRequest {
        run: run.clone(),
        title: "t".into(),
        body: String::new(),
        draft: true,
        keep_pushing: true,
        reviewers: Vec::new(),
        sibling_edits: Vec::new(),
    });
    let seen = updates(&host, &mut channels, Duration::from_secs(2));
    assert!(
        seen.iter().any(|update| matches!(
            update,
            HostUpdate::ShipFailed { run: answered, .. } if *answered == run
        )),
        "{seen:?}"
    );
}
