use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_client::review_merge::{Action, MergeState};
use heiko_ui_state::{
    pull_request::{
        Checks,
        PrCommit,
        PrState,
        PullRequest,
        RepoPullRequest,
        Review,
        Revisions,
    },
    route::Route,
    ship::Stage,
    update::HostUpdate,
    view::{Ending, RunStatus, RunView},
    workspace::WorkspaceEvent,
};

use super::*;

const REVIEW_MERGE_ROOT: &str = r#"
local ui = require("heiko").ui
local review_status = require("review-status")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.review_status then
        return review_status.render(window.review_status, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const REV_AGENT_A: &str = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REV_AGENT_B: &str = "3f2a91c0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REV_PLUGINS_A: &str = "9c4d10e2cccccccccccccccccccccccccccccccc";
const REV_PLUGINS_B: &str = "9c4d10e2dddddddddddddddddddddddddddddddd";

fn install_review_merge_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), REVIEW_MERGE_ROOT.into()),
                (
                    "review-status".into(),
                    include_str!(
                        "../../../../../../client/default/src/review-status.luau"
                    )
                    .into(),
                ),
                (
                    "review-draft".into(),
                    include_str!(
                        "../../../../../../client/default/src/review-draft.luau"
                    )
                    .into(),
                ),
                (
                    "review-merge".into(),
                    include_str!(
                        "../../../../../../client/default/src/review-merge.luau"
                    )
                    .into(),
                ),
                (
                    "review-open".into(),
                    include_str!(
                        "../../../../../../client/default/src/review-open.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(needle)
                || el.label.as_deref() == Some(needle))
    })
}

fn client_control_id(runner: &RuneScreenRunner, key: &str) -> Option<String> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        return None;
    };
    let live = live.lock().unwrap();
    let rendered = live.rendered.as_ref()?;
    let local = LocalControl {
        entity: None,
        key: NodeKey(key.to_owned()),
    };
    let _handle = live.registry.handle(rendered.mount, &local)?;
    let control_key = live.registry.control_key(rendered.mount, &local)?;
    Some(control_id(&control_key))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    let client_key = client_control_id(runner, key);
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.key.as_deref() == Some(key)
                || (client_key.is_some() && el.key == client_key))
    })
}

fn click_control(runner: &mut RuneScreenRunner, key: &str) {
    let client_key = client_control_id(runner, key)
        .unwrap_or_else(|| panic!("missing client control {key:?}"));
    runner.click(&client_key).unwrap();
}

fn merge_events(events: &[WorkspaceEvent]) -> Vec<&RunId> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::MergePullRequest { run } => Some(run),
            _ => None,
        })
        .collect()
}

fn make_finished_run(id: &str) -> RunView {
    let mut run =
        RunView::new(RunId(id.into()), "Honor retry-after", "coder", "model");
    run.status = RunStatus::Finished(StopReason::Stop);
    run.heads.insert("heiko-agent".into(), REV_AGENT_A.into());
    run.heads
        .insert("heiko-plugins".into(), REV_PLUGINS_A.into());
    run
}

fn ready_multi_repo_pr() -> PullRequest {
    PullRequest {
        repo: "cfcosta/heiko-agent".into(),
        repo_name: "heiko-agent".into(),
        head: "heiko/retry-after-3f2a91".into(),
        base: "main".into(),
        mergeable: true,
        summary: "3 files over 6 turns".into(),
        tests: Some("14 tests passed".into()),
        title: "Honor retry-after on 429 and 503".into(),
        body: "Respect retry-after headers.".into(),
        commits: vec![PrCommit {
            title: "feat(heiko-ai): honor retry-after".into(),
            added: 42,
            removed: 8,
        }],
        draft: false,
        keep_pushing: true,
        push_error: None,
        state: PrState::Opened {
            number: 142,
            url: "https://github.com/cfcosta/heiko-agent/pull/142".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        },
        revisions: Revisions {
            revision: Some(REV_AGENT_A.into()),
            pushed: Some(REV_AGENT_A.into()),
            tests_on: Some(REV_AGENT_A.into()),
            checks_on: Some(REV_AGENT_A.into()),
        },
        siblings: vec![RepoPullRequest {
            repo: "cfcosta/heiko-plugins".into(),
            repo_name: "heiko-plugins".into(),
            head: "heiko/retry-after-3f2a91".into(),
            base: "main".into(),
            mergeable: true,
            summary: "1 file".into(),
            tests: None,
            title: "Update plugin retry handling".into(),
            body: "Align plugin retries.".into(),
            commits: vec![PrCommit {
                title: "chore(plugins): retry helper".into(),
                added: 12,
                removed: 3,
            }],
            draft: false,
            push_error: None,
            state: PrState::Opened {
                number: 19,
                url: "https://github.com/cfcosta/heiko-plugins/pull/19".into(),
                checks: Checks::Passed,
                review: Review::Approved,
                mergeable: true,
            },
            revisions: Revisions {
                revision: Some(REV_PLUGINS_A.into()),
                pushed: Some(REV_PLUGINS_A.into()),
                tests_on: None,
                checks_on: Some(REV_PLUGINS_A.into()),
            },
        }],
        local_bookmarks: Vec::new(),
    }
}

#[test]
fn review_merge_drives_multi_repo_merge_failure_resize_retry_and_merged_outcome()
 {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_merge_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_finished_run("retry-after"))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(ready_multi_repo_pr()),
        },
        2,
    );
    state.navigate_workspace(Route::PullRequest(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    assert!(has_key(&runner, "ship-merge"));

    // Verify captured ReviewMerge carries exact sorted full SHAs for both repos.
    let captured = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .expect("review merge projection");
    assert_eq!(captured.view.state, MergeState::Ready);
    assert!(captured.view.can_merge);
    assert!(!captured.view.can_retry);
    assert_eq!(captured.view.revisions.len(), 2);
    assert_eq!(captured.view.revisions[0].repo, "cfcosta/heiko-agent");
    assert_eq!(
        captured.view.revisions[0].head_revision.as_deref(),
        Some(REV_AGENT_A)
    );
    assert_eq!(captured.view.revisions[1].repo, "cfcosta/heiko-plugins");
    assert_eq!(
        captured.view.revisions[1].head_revision.as_deref(),
        Some(REV_PLUGINS_A)
    );
    assert!(captured.view.outcome.is_none());

    // Trigger Merge -> emits exactly ONE MergePullRequest and enters Merging.
    let old_binding = captured
        .view
        .bind(Action::Merge {
            run: "retry-after".into(),
            revisions: captured.view.revisions.clone(),
            confirmed: true,
        })
        .expect("ready binding");
    click_control(&mut runner, "ship-merge");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(merge_events(&events), vec![&run_id]);
    runner.settle();

    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Merging);
    assert!(!has_key(&runner, "ship-merge"));
    assert!(has_text(&runner, "Merging..."));

    // Replaying the prior binding while Merging MUST emit 0 events.
    let merging_view = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .unwrap();
    assert_eq!(merging_view.view.state, MergeState::Merging);
    assert!(!merging_view.admits(&old_binding));
    merging_view.apply(runner.state_mut(), &old_binding);
    assert!(
        merge_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // Deliver ShipFailed -> enters Failed with Retry merge.
    runner.state_mut().apply_host_update(
        &HostUpdate::ShipFailed {
            run: run_id.clone(),
            error: "branch protection check failed".into(),
        },
        3,
    );
    runner.settle();
    assert!(has_text(&runner, "Merge failed"));
    assert!(has_text(&runner, "branch protection check failed"));
    assert!(has_key(&runner, "ship-merge"));

    // Failure & retry state survives viewport resize cleanly.
    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(has_text(&runner, "Merge failed"));
    assert!(has_key(&runner, "ship-merge"));
    assert!(
        merge_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    runner.resize(1280.0, 860.0);
    runner.settle();
    assert!(has_text(&runner, "Merge failed"));
    assert!(has_key(&runner, "ship-merge"));

    // Retry emits exactly ONE MergePullRequest.
    click_control(&mut runner, "ship-merge");
    let retry_events = runner.state_mut().take_workspace_events();
    assert_eq!(merge_events(&retry_events), vec![&run_id]);
    runner.settle();
    assert!(!has_key(&runner, "ship-merge"));

    // Authoritative Merged stage clears button and shows outcome.
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequestMerged {
            run: run_id.clone(),
            prs: 2,
        },
        4,
    );
    let mut merged_run = make_finished_run("retry-after");
    merged_run.ending = Some(Ending::Merged { prs: 2 });
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(merged_run)), 5);
    runner.settle();

    let merged_view = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .unwrap();
    assert_eq!(merged_view.view.state, MergeState::Merged);
    assert!(!merged_view.view.can_merge);
    assert_eq!(
        merged_view.view.outcome.as_deref(),
        Some("Merged 2 pull requests")
    );
    assert!(!has_key(&runner, "ship-merge"));
    assert!(has_text(&runner, "Merged 2 pull requests"));
}

#[test]
fn review_merge_rejects_sibling_drift_late_green_obsolete_success_peer_error_and_prefix_collision()
 {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_merge_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_finished_run("retry-after"))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(ready_multi_repo_pr()),
        },
        2,
    );
    state.navigate_workspace(Route::PullRequest(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    // Capture a valid binding while Ready, before mutations invalidate it.
    let ready_capture = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .unwrap();
    let stale_binding = ready_capture
        .view
        .bind(Action::Merge {
            run: "retry-after".into(),
            revisions: ready_capture.view.revisions.clone(),
            confirmed: true,
        })
        .expect("ready binding");

    // 1. Peer run error MUST NOT leak into this run's merge state.
    runner.state_mut().apply_host_update(
        &HostUpdate::ShipFailed {
            run: RunId("peer-run".into()),
            error: "peer run exploded".into(),
        },
        3,
    );
    runner.settle();
    let after_peer = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .unwrap();
    assert_eq!(after_peer.view.state, MergeState::Ready);
    assert!(after_peer.view.error.is_none());
    assert!(!has_text(&runner, "peer run exploded"));

    // 2. Sibling head drift blocks merge and rejects stale binding.
    runner.state_mut().apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_A.into()),
                ("heiko-plugins".into(), REV_PLUGINS_B.into()),
            ]
            .into(),
        },
        4,
    );
    runner.settle();
    let drifted = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .unwrap();
    assert_eq!(drifted.view.state, MergeState::Unavailable);
    assert!(!drifted.view.can_merge);
    assert!(!has_key(&runner, "ship-merge"));
    assert!(!drifted.admits(&stale_binding));
    drifted.apply(runner.state_mut(), &stale_binding);
    assert!(
        merge_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 3. 8-char hash collision + late green validation on earlier SHA MUST NOT authorize merge.
    let mut collision_pr = ready_multi_repo_pr();
    collision_pr.revisions.revision = Some(REV_AGENT_B.into());
    collision_pr.revisions.pushed = Some(REV_AGENT_B.into());
    collision_pr.revisions.checks_on = Some(REV_AGENT_A.into());
    runner.state_mut().apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_B.into()),
                ("heiko-plugins".into(), REV_PLUGINS_A.into()),
            ]
            .into(),
        },
        5,
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(collision_pr),
        },
        6,
    );
    runner.settle();
    let collided = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .unwrap();
    assert_eq!(collided.view.state, MergeState::Unavailable);
    assert!(!collided.view.can_merge);
    assert!(collided.view.outcome.is_none());
    assert!(!has_key(&runner, "ship-merge"));
    assert!(!collided.admits(&stale_binding));
    collided.apply(runner.state_mut(), &stale_binding);
    assert!(
        merge_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 4. Obsolete PullRequestMerged for a different run MUST NOT mark this run merged.
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequestMerged {
            run: RunId("peer-run".into()),
            prs: 1,
        },
        7,
    );
    runner.settle();
    let still_unmerged = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_merge::ReviewMerge::capture,
        )
        .unwrap();
    assert_eq!(still_unmerged.view.state, MergeState::Unavailable);
    assert!(still_unmerged.view.outcome.is_none());
    assert!(!has_text(&runner, "Merged 2 pull requests"));
    assert!(
        merge_events(&runner.state_mut().take_workspace_events()).is_empty()
    );
}
