use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_client::review_status::{Action, Freshness};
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
use crate::state::DesktopAction;

const REVIEW_ROOT: &str = r#"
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

fn install_review_status_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), REVIEW_ROOT.into()),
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
    let luau_key = match key {
        "ship-write" => "review-draft-write",
        other => other,
    };
    let client_key = client_control_id(runner, luau_key);
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.key.as_deref() == Some(key)
                || (client_key.is_some() && el.key == client_key))
    })
}

fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<rune::ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let el = button_by_label(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let key = el.key.expect("button key");
    runner.click(&key).unwrap();
}

fn make_run(id: &str, status: RunStatus) -> RunView {
    let mut run =
        RunView::new(RunId(id.into()), "Honor retry-after", "coder", "model");
    run.status = status;
    run.heads.insert("heiko-agent".into(), REV_AGENT_A.into());
    run.heads
        .insert("heiko-plugins".into(), REV_PLUGINS_A.into());
    run
}

fn multi_repo_pr(state_agent: PrState, state_plugins: PrState) -> PullRequest {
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
        state: state_agent,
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
            state: state_plugins,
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

fn assert_no_ship_mutations(events: &[WorkspaceEvent]) {
    for ev in events {
        assert!(
            !matches!(
                ev,
                WorkspaceEvent::PreparePullRequest { .. }
                    | WorkspaceEvent::CreatePullRequest { .. }
                    | WorkspaceEvent::MergePullRequest { .. }
            ),
            "unexpected ship mutation while reading review status: {ev:?}"
        );
    }
}

#[test]
fn review_status_drives_all_stages_multi_repo_overlong_branch_and_exact_actions()
 {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_status_root(&mut state);

    // 1. Working stage (run live, no PR).
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run("retry-after", RunStatus::Running))),
        1,
    );
    state.navigate_workspace(Route::PullRequest(run_id.clone()));
    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Working);
    assert!(has_text(&runner, ship.stage.label()));
    assert!(!has_key(&runner, "ship-write"));
    assert!(!has_key(&runner, "ship-open"));
    assert!(!has_key(&runner, "ship-merge"));
    assert_no_ship_mutations(&runner.state_mut().take_workspace_events());

    // 2. Draft stage with multi-repo + overlong branch name.
    runner.state_mut().apply_host_update(
        &HostUpdate::Run(Box::new(make_run(
            "retry-after",
            RunStatus::Finished(StopReason::Stop),
        ))),
        2,
    );
    let mut draft_pr = multi_repo_pr(PrState::Draft, PrState::Draft);
    draft_pr.head = format!("heiko/{}", "very-long-branch-segment-".repeat(10));
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(draft_pr),
        },
        3,
    );
    runner.settle();

    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Draft);
    assert!(has_text(&runner, ship.stage.label()));
    assert!(has_text(&runner, "feat(heiko-ai): honor retry-after"));
    assert!(has_key(&runner, "ship-open"));
    assert!(has_key(&runner, "ship-write"));
    assert_no_ship_mutations(&runner.state_mut().take_workspace_events());

    // Switch selected repo to heiko-plugins -> commits update, 0 mutations.
    click_label(&mut runner, "heiko-plugins · Draft");
    runner.settle();
    assert!(has_text(&runner, "chore(plugins): retry helper"));
    assert_no_ship_mutations(&runner.state_mut().take_workspace_events());

    // 3. Outdated stage (head advances after draft).
    runner.state_mut().apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_B.into()),
                ("heiko-plugins".into(), REV_PLUGINS_A.into()),
            ]
            .into(),
        },
        4,
    );
    runner.settle();
    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Outdated);
    assert!(has_text(&runner, ship.stage.label()));
    for blocker in &ship.blockers {
        assert!(has_text(&runner, blocker), "missing blocker: {blocker}");
    }
    assert!(has_key(&runner, "ship-write"));
    assert!(!has_key(&runner, "ship-open"));

    // Return head to draft revision so Draft offers ship-open, then click it.
    runner.state_mut().apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_A.into()),
                ("heiko-plugins".into(), REV_PLUGINS_A.into()),
            ]
            .into(),
        },
        5,
    );
    runner.settle();
    let open_id =
        client_control_id(&runner, "ship-open").expect("Luau ship-open button");
    runner.click(&open_id).unwrap();
    let open_events = runner.state_mut().take_workspace_events();
    assert!(open_events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::CreatePullRequest { run, .. } if run == &run_id
    )));

    // 4. Failed stage (answers pending Opening).
    runner.state_mut().apply_host_update(
        &HostUpdate::ShipFailed {
            run: run_id.clone(),
            error: "GitHub token expired".into(),
        },
        6,
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequestState {
            run: run_id.clone(),
            state: PrState::Failed("GitHub token expired".into()),
        },
        7,
    );
    runner.settle();
    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Failed);
    assert!(has_text(&runner, "Failed"));
    assert!(has_text(&runner, "GitHub token expired"));
    assert!(has_key(&runner, "ship-write"));

    // 5. InReview -> Ready with safe external link + unsafe URL rejection.
    runner.state_mut().apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_A.into()),
                ("heiko-plugins".into(), REV_PLUGINS_A.into()),
            ]
            .into(),
        },
        8,
    );
    let safe_url = "https://github.com/cfcosta/heiko-agent/pull/142";
    let opened_pr = multi_repo_pr(
        PrState::Opened {
            number: 142,
            url: safe_url.into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        },
        PrState::Opened {
            number: 19,
            url: "javascript:alert(1)".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        },
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(opened_pr),
        },
        9,
    );
    runner.settle();

    // Currently heiko-plugins is selected, whose URL is unsafe -> NO Open on GitHub button!
    assert!(button_by_label(&runner, "Open on GitHub").is_none());

    // Switch back to heiko-agent (safe https URL) -> Open on GitHub appears and queues exact URL.
    click_label(&mut runner, "heiko-agent · Open #142");
    runner.settle();
    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Ready);
    assert!(has_text(&runner, "Ready to merge"));
    assert!(has_key(&runner, "ship-merge"));
    click_label(&mut runner, "Open on GitHub");
    let actions = runner.state_mut().take_desktop_actions();
    assert_eq!(actions, vec![DesktopAction::OpenUrl(safe_url.to_owned())]);

    // 6. Merged stage.
    let mut merged_run =
        make_run("retry-after", RunStatus::Finished(StopReason::Stop));
    merged_run.ending = Some(Ending::Merged { prs: 2 });
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(merged_run)), 10);
    runner.settle();
    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Merged);
    assert!(has_text(&runner, "Merged"));
    assert!(!has_key(&runner, "ship-merge"));

    // Back to run navigates cleanly without ship mutations.
    click_label(&mut runner, "Back to run");
    runner.settle();
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(run_id)
    );
    assert_no_ship_mutations(&runner.state_mut().take_workspace_events());
}

#[test]
fn review_status_stale_green_checks_and_shortened_revision_prefix_collision() {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_status_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run(
            "retry-after",
            RunStatus::Finished(StopReason::Stop),
        ))),
        1,
    );
    // Old green checks on REV_AGENT_A, while pushed is REV_AGENT_B (identical
    // 8-char prefix `3f2a91c0`, different full SHA!).
    let mut stale_pr = multi_repo_pr(
        PrState::Opened {
            number: 142,
            url: "https://github.com/cfcosta/heiko-agent/pull/142".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        },
        PrState::Opened {
            number: 19,
            url: "https://github.com/cfcosta/heiko-plugins/pull/19".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        },
    );
    stale_pr.revisions.revision = Some(REV_AGENT_B.into());
    stale_pr.revisions.pushed = Some(REV_AGENT_B.into());
    stale_pr.revisions.checks_on = Some(REV_AGENT_A.into());
    state.apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_B.into()),
                ("heiko-plugins".into(), REV_PLUGINS_A.into()),
            ]
            .into(),
        },
        2,
    );
    state.apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(stale_pr),
        },
        3,
    );
    state.navigate_workspace(Route::PullRequest(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::InReview);
    assert!(!has_text(&runner, "Ready to merge"));
    assert!(has_text(&runner, "In review"));
    assert!(!has_key(&runner, "ship-merge"));
    assert!(!ship.blockers.is_empty());
    for blocker in &ship.blockers {
        assert!(has_text(&runner, blocker), "missing blocker: {blocker}");
    }

    // Verify captured view preserves full opaque revisions and rejects prefix selection.
    let captured = runner.state().with_workspace(|ws| {
        crate::shell::luau_root::review_status::ReviewStatus::capture(
            ws, None, false,
        )
        .unwrap()
    });
    let checks_val = captured
        .view
        .validations
        .iter()
        .find(|v| v.repo == "heiko-agent" && v.kind == "Checks")
        .expect("checks validation");
    assert_eq!(checks_val.on_revision.as_deref(), Some(REV_AGENT_A));
    assert!(!checks_val.vouches);
    assert_eq!(
        checks_val.freshness,
        Freshness::Stale {
            now_revision: REV_AGENT_B.into(),
            now_short: "3f2a91c0".into(),
        }
    );
    assert!(
        captured
            .view
            .bind(Action::SelectRepo {
                repo: "cfcosta/heiko-agent".into(),
                revision: Some("3f2a91c0".into()),
            })
            .is_none(),
        "shortened 8-char prefix must not match"
    );
    assert!(
        captured
            .view
            .bind(Action::SelectRepo {
                repo: "cfcosta/heiko-agent".into(),
                revision: Some(REV_AGENT_A.into()),
            })
            .is_none(),
        "different full SHA with same 8-char prefix must not match"
    );
    assert!(
        captured
            .view
            .bind(Action::SelectRepo {
                repo: "cfcosta/heiko-agent".into(),
                revision: Some(REV_AGENT_B.into()),
            })
            .is_some(),
        "exact full opaque revision must match"
    );
    assert_no_ship_mutations(&runner.state_mut().take_workspace_events());
}
