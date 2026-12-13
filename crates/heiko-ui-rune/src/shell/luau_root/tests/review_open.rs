use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_client::review_open::{Action, OpenState};
use heiko_ui_state::{
    pull_request::{
        Checks,
        PrCommit,
        PrDraftEdit,
        PrState,
        PullRequest,
        RepoPullRequest,
        Review,
        Revisions,
    },
    route::Route,
    ship::Stage,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};

use super::*;

const REVIEW_OPEN_ROOT: &str = r#"
local ui = require("heiko").ui
local review_draft = require("review-draft")
local review_open = require("review-open")
return ui.root { id = "window", render = function(window, nav, body, children)
    local items = {}
    if window.review_draft then
        table.insert(items, review_draft.render(window.review_draft, nav, children))
    end
    if window.review_open then
        local open_piece = review_open.render(window.review_open, window, nav)
        if open_piece then
            table.insert(items, open_piece)
        end
    end
    if #items > 0 then
        return ui.stack(items)
    end
    return ui.stack({ body })
end }
"#;

const REPO_AGENT: &str = "cfcosta/heiko-agent";
const REPO_PLUGINS: &str = "cfcosta/heiko-plugins";
const REV_AGENT_A: &str = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REV_PLUGINS_A: &str = "9c4d10e2cccccccccccccccccccccccccccccccc";
const REV_PLUGINS_B: &str = "9c4d10e2dddddddddddddddddddddddddddddddd";

fn install_review_open_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), REVIEW_OPEN_ROOT.into()),
                (
                    "review-draft".into(),
                    include_str!(
                        "../../../../../../client/default/src/review-draft.luau"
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

fn type_into(runner: &mut RuneScreenRunner, key: &str, suffix: &str) {
    runner.click(key).unwrap();
    for ch in suffix.chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.settle();
}

struct CapturedCreate {
    run: RunId,
    title: String,
    body: String,
    draft: bool,
    keep_pushing: bool,
    sibling_edits: Vec<PrDraftEdit>,
}

fn create_events(events: &[WorkspaceEvent]) -> Vec<CapturedCreate> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::CreatePullRequest {
                run,
                title,
                body,
                draft,
                keep_pushing,
                sibling_edits,
                ..
            } => Some(CapturedCreate {
                run: run.clone(),
                title: title.clone(),
                body: body.clone(),
                draft: *draft,
                keep_pushing: *keep_pushing,
                sibling_edits: sibling_edits.clone(),
            }),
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

fn draft_multi_repo_pr(with_sibling: bool) -> PullRequest {
    let siblings = if with_sibling {
        vec![RepoPullRequest {
            repo: REPO_PLUGINS.into(),
            repo_name: "heiko-plugins".into(),
            head: "heiko/retry-after-3f2a91".into(),
            base: "main".into(),
            mergeable: true,
            summary: "1 file".into(),
            tests: None,
            title: "Update plugin retries".into(),
            body: "Align plugin backoff.".into(),
            commits: vec![PrCommit {
                title: "chore(plugins): retry helper".into(),
                added: 12,
                removed: 3,
            }],
            draft: false,
            push_error: None,
            state: PrState::Draft,
            revisions: Revisions {
                revision: Some(REV_PLUGINS_A.into()),
                pushed: Some(REV_PLUGINS_A.into()),
                tests_on: None,
                checks_on: None,
            },
        }]
    } else {
        Vec::new()
    };
    PullRequest {
        repo: REPO_AGENT.into(),
        repo_name: "heiko-agent".into(),
        head: "heiko/retry-after-3f2a91".into(),
        base: "main".into(),
        mergeable: true,
        summary: "3 files over 6 turns".into(),
        tests: Some("14 tests passed".into()),
        title: "Honor retry-after".into(),
        body: "Respect 429 headers.".into(),
        commits: vec![PrCommit {
            title: "feat(heiko-ai): honor retry-after".into(),
            added: 42,
            removed: 8,
        }],
        draft: false,
        keep_pushing: true,
        push_error: None,
        state: PrState::Draft,
        revisions: Revisions {
            revision: Some(REV_AGENT_A.into()),
            pushed: Some(REV_AGENT_A.into()),
            tests_on: Some(REV_AGENT_A.into()),
            checks_on: None,
        },
        siblings,
        local_bookmarks: Vec::new(),
    }
}

fn opened_multi_repo_pr() -> PullRequest {
    let mut pr = draft_multi_repo_pr(true);
    pr.title = "Honor retry-after v2".into();
    pr.body = "Respect 429 headers. Cap at 60s.".into();
    pr.state = PrState::Opened {
        number: 142,
        url: "https://github.com/cfcosta/heiko-agent/pull/142".into(),
        checks: Checks::Running,
        review: Review::Pending,
        mergeable: true,
    };
    pr.siblings[0].title = "Update plugin retries v2".into();
    pr.siblings[0].body = "Align plugin backoff. Add jitter.".into();
    pr.siblings[0].state = PrState::Opened {
        number: 19,
        url: "https://github.com/cfcosta/heiko-plugins/pull/19".into(),
        checks: Checks::Running,
        review: Review::Pending,
        mergeable: true,
    };
    pr
}

#[test]
fn client_review_open_edits_two_repos_opens_retries_and_disables_pending() {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_open_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_finished_run("retry-after"))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(draft_multi_repo_pr(true)),
        },
        2,
    );
    state.navigate_workspace(Route::PullRequest(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    assert!(has_key(&runner, "ship-open"));

    // Edit both repositories' titles and bodies via the scoped draft inputs.
    type_into(&mut runner, &format!("pr-title-{REPO_AGENT}"), " v2");
    type_into(
        &mut runner,
        &format!("pr-body-{REPO_AGENT}"),
        " Cap at 60s.",
    );
    type_into(&mut runner, &format!("pr-title-{REPO_PLUGINS}"), " v2");
    type_into(
        &mut runner,
        &format!("pr-body-{REPO_PLUGINS}"),
        " Add jitter.",
    );

    // Verify captured ReviewOpen carries exact edited texts and full SHAs.
    let captured = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .expect("review open projection");
    assert_eq!(captured.view.state, OpenState::Ready);
    assert!(captured.view.can_open);
    assert!(!captured.view.can_retry);
    assert_eq!(captured.view.repos.len(), 2);
    assert_eq!(captured.view.repos[0].repo, REPO_AGENT);
    assert_eq!(
        captured.view.repos[0].head_revision.as_deref(),
        Some(REV_AGENT_A)
    );
    assert_eq!(captured.view.repos[0].base, "main");
    assert_eq!(captured.view.repos[0].title, "Honor retry-after v2");
    assert_eq!(
        captured.view.repos[0].body,
        "Respect 429 headers. Cap at 60s."
    );
    assert_eq!(captured.view.repos[1].repo, REPO_PLUGINS);
    assert_eq!(
        captured.view.repos[1].head_revision.as_deref(),
        Some(REV_PLUGINS_A)
    );
    assert_eq!(captured.view.repos[1].title, "Update plugin retries v2");
    assert_eq!(
        captured.view.repos[1].body,
        "Align plugin backoff. Add jitter."
    );

    let old_binding = captured
        .view
        .bind(Action::Open {
            run: "retry-after".into(),
            proposal_version: captured.view.proposal_version.clone(),
            repos: captured.view.repos.clone(),
            confirmed: true,
        })
        .expect("ready binding");

    // Click Open -> emits exactly ONE CreatePullRequest with exact sibling_edits.
    click_control(&mut runner, "ship-open");
    let created = create_events(&runner.state_mut().take_workspace_events());
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].run, run_id);
    assert_eq!(created[0].title, "Honor retry-after v2");
    assert_eq!(created[0].body, "Respect 429 headers. Cap at 60s.");
    assert!(!created[0].draft);
    assert!(created[0].keep_pushing);
    assert_eq!(
        created[0].sibling_edits,
        vec![PrDraftEdit {
            repo: REPO_PLUGINS.into(),
            title: "Update plugin retries v2".into(),
            body: "Align plugin backoff. Add jitter.".into(),
        }]
    );
    runner.settle();

    // Pending disables repeat activation at desktop and phone widths.
    let ship = runner.state().with_workspace(|ws| ws.review_ship(&run_id));
    assert_eq!(ship.stage, Stage::Opening);
    assert!(!has_key(&runner, "ship-open"));
    assert!(has_text(&runner, "Opening pull request..."));

    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(!has_key(&runner, "ship-open"));
    assert!(has_text(&runner, "Opening pull request..."));
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    runner.resize(1280.0, 860.0);
    runner.settle();
    assert!(!has_key(&runner, "ship-open"));

    // Replaying prior binding while Opening MUST emit 0 events.
    let opening_view = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_eq!(opening_view.view.state, OpenState::Opening);
    assert!(!opening_view.admits(&old_binding));
    opening_view.apply(runner.state_mut(), &old_binding);
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // Fake forge rejects open -> Failed with Retry open control surviving resize.
    runner.state_mut().apply_host_update(
        &HostUpdate::ShipFailed {
            run: run_id.clone(),
            error: "forge rejected create: branch protected".into(),
        },
        3,
    );
    runner.settle();
    assert!(has_text(&runner, "Open failed"));
    assert!(has_text(&runner, "forge rejected create: branch protected"));
    assert!(has_key(&runner, "ship-open"));

    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(has_text(&runner, "Open failed"));
    assert!(has_key(&runner, "ship-open"));
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    runner.resize(1280.0, 860.0);
    runner.settle();

    // Intentional retry emits exactly ONE CreatePullRequest with exact same edits.
    click_control(&mut runner, "ship-open");
    let retried = create_events(&runner.state_mut().take_workspace_events());
    assert_eq!(retried.len(), 1);
    assert_eq!(retried[0].run, run_id);
    assert_eq!(retried[0].title, "Honor retry-after v2");
    assert_eq!(retried[0].body, "Respect 429 headers. Cap at 60s.");
    assert_eq!(
        retried[0].sibling_edits,
        vec![PrDraftEdit {
            repo: REPO_PLUGINS.into(),
            title: "Update plugin retries v2".into(),
            body: "Align plugin backoff. Add jitter.".into(),
        }]
    );
    runner.settle();
    assert!(!has_key(&runner, "ship-open"));

    // Authoritative opened response settles request into Opened with outcome.
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(opened_multi_repo_pr()),
        },
        4,
    );
    runner.settle();
    let opened_view = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_eq!(opened_view.view.state, OpenState::Opened);
    assert!(!opened_view.view.can_open);
    assert_eq!(
        opened_view.view.outcome.as_deref(),
        Some("Opened 2 pull requests")
    );
    assert!(!has_key(&runner, "ship-open"));
    assert!(has_text(&runner, "Opened 2 pull requests"));
}

#[test]
fn client_review_open_rejects_head_drift_removed_repo_expired_grant_and_unrelated_response()
 {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_open_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_finished_run("retry-after"))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(draft_multi_repo_pr(true)),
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
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    let stale_binding = ready_capture
        .view
        .bind(Action::Open {
            run: "retry-after".into(),
            proposal_version: ready_capture.view.proposal_version.clone(),
            repos: ready_capture.view.repos.clone(),
            confirmed: true,
        })
        .expect("ready binding");

    // 1. Unrelated peer run failure & PR response MUST NOT leak into retry-after.
    runner.state_mut().apply_host_update(
        &HostUpdate::ShipFailed {
            run: RunId("peer-run".into()),
            error: "peer open failed".into(),
        },
        3,
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: RunId("peer-run".into()),
            pr: Box::new(opened_multi_repo_pr()),
        },
        4,
    );
    runner.settle();
    let after_peer = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_eq!(after_peer.view.state, OpenState::Ready);
    assert!(after_peer.view.error.is_none());
    assert!(!has_text(&runner, "peer open failed"));

    // 2. Replacing confirmed draft text while prompt open rejects prior binding.
    type_into(
        &mut runner,
        &format!("pr-title-{REPO_PLUGINS}"),
        " (changed)",
    );
    let after_edit = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_ne!(
        after_edit.view.proposal_version,
        ready_capture.view.proposal_version
    );
    assert!(!after_edit.admits(&stale_binding));
    after_edit.apply(runner.state_mut(), &stale_binding);
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 3. Head drift (including 8-char prefix collision) revokes Open & rejects stale binding.
    runner.state_mut().apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_A.into()),
                ("heiko-plugins".into(), REV_PLUGINS_B.into()),
            ]
            .into(),
        },
        5,
    );
    runner.settle();
    let drifted = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_eq!(drifted.view.state, OpenState::Unavailable);
    assert!(!drifted.view.can_open);
    assert!(!has_key(&runner, "ship-open"));
    assert!(!drifted.admits(&stale_binding));
    drifted.apply(runner.state_mut(), &stale_binding);
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 4. Removed repository invalidates the 2-repo binding with zero external calls.
    runner.state_mut().apply_host_update(
        &HostUpdate::RunHeads {
            run: run_id.clone(),
            heads: [
                ("heiko-agent".into(), REV_AGENT_A.into()),
                ("heiko-plugins".into(), REV_PLUGINS_A.into()),
            ]
            .into(),
        },
        6,
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(draft_multi_repo_pr(false)),
        },
        7,
    );
    runner.settle();
    let removed_repo = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_eq!(removed_repo.view.repos.len(), 1);
    assert!(!removed_repo.admits(&stale_binding));
    let single_repo_binding = removed_repo
        .view
        .bind(Action::Open {
            run: "retry-after".into(),
            proposal_version: removed_repo.view.proposal_version.clone(),
            repos: removed_repo.view.repos.clone(),
            confirmed: true,
        })
        .expect("single-repo binding");
    removed_repo.apply(runner.state_mut(), &stale_binding);
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 5. Expired open grant (run resumes / becomes live) revokes Open & rejects fresh binding.
    let mut running = make_finished_run("retry-after");
    running.status = RunStatus::Running;
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(running)), 8);
    runner.settle();
    let expired = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_eq!(expired.view.state, OpenState::Unavailable);
    assert!(!expired.view.can_open);
    assert!(!has_key(&runner, "ship-open"));
    assert!(!expired.admits(&single_repo_binding));
    expired.apply(runner.state_mut(), &single_repo_binding);
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 6. Unrelated PR response while Opening MUST NOT settle this run's Open request.
    runner.state_mut().apply_host_update(
        &HostUpdate::Run(Box::new(make_finished_run("retry-after"))),
        9,
    );
    runner.settle();
    click_control(&mut runner, "ship-open");
    assert_eq!(
        create_events(&runner.state_mut().take_workspace_events()).len(),
        1
    );
    runner.settle();

    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: RunId("peer-run".into()),
            pr: Box::new(opened_multi_repo_pr()),
        },
        10,
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequestState {
            run: RunId("peer-run".into()),
            state: PrState::Opened {
                number: 999,
                url: "https://github.com/cfcosta/heiko-agent/pull/999".into(),
                checks: Checks::Passed,
                review: Review::Approved,
                mergeable: true,
            },
        },
        11,
    );
    runner.settle();

    let still_opening = runner
        .state()
        .with_workspace(
            crate::shell::luau_root::review_open::ReviewOpen::capture,
        )
        .unwrap();
    assert_eq!(still_opening.view.state, OpenState::Opening);
    assert!(!still_opening.view.can_open);
    assert!(still_opening.view.outcome.is_none());
    assert!(has_text(&runner, "Opening pull request..."));
    assert!(!has_text(&runner, "Opened 2 pull requests"));
    assert!(
        create_events(&runner.state_mut().take_workspace_events()).is_empty()
    );
}
