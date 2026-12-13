use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_client::review_draft::{
    Action,
    WriteState,
    body_slot_name,
    title_slot_name,
};
use heiko_ui_state::{
    pull_request::{
        PrCommit,
        PrDraftEdit,
        PrState,
        PullRequest,
        RepoPullRequest,
        Revisions,
    },
    route::Route,
    ship::ShipIntent,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};

use super::*;

const REVIEW_DRAFT_ROOT: &str = r#"
local ui = require("heiko").ui
local review_draft = require("review-draft")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.review_draft then
        return review_draft.render(window.review_draft, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const REPO_AGENT: &str = "cfcosta/heiko-agent";
const REPO_PLUGINS: &str = "cfcosta/heiko-plugins";
const REV_AGENT_A: &str = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REV_PLUGINS_A: &str = "9c4d10e2cccccccccccccccccccccccccccccccc";

fn install_review_draft_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), REVIEW_DRAFT_ROOT.into()),
                (
                    "review-draft".into(),
                    include_str!(
                        "../../../../../../client/default/src/review-draft.luau"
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

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<ElementInfo> {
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

fn make_finished_run(id: &str) -> RunView {
    let mut run =
        RunView::new(RunId(id.into()), "Honor retry-after", "coder", "model");
    run.status = RunStatus::Finished(StopReason::Stop);
    run.heads.insert("heiko-agent".into(), REV_AGENT_A.into());
    run.heads
        .insert("heiko-plugins".into(), REV_PLUGINS_A.into());
    run
}

fn multi_repo_draft(
    agent_title: &str,
    agent_body: &str,
    plugins_title: &str,
    plugins_body: &str,
) -> PullRequest {
    PullRequest {
        repo: REPO_AGENT.into(),
        repo_name: "heiko-agent".into(),
        head: "heiko/retry-after-3f2a91".into(),
        base: "main".into(),
        mergeable: true,
        summary: "3 files over 6 turns".into(),
        tests: Some("14 tests passed".into()),
        title: agent_title.into(),
        body: agent_body.into(),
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
        siblings: vec![RepoPullRequest {
            repo: REPO_PLUGINS.into(),
            repo_name: "heiko-plugins".into(),
            head: "heiko/retry-after-3f2a91".into(),
            base: "main".into(),
            mergeable: true,
            summary: "1 file".into(),
            tests: None,
            title: plugins_title.into(),
            body: plugins_body.into(),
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
        }],
        local_bookmarks: Vec::new(),
    }
}

fn reordered_multi_repo_draft(
    plugins_title: &str,
    plugins_body: &str,
    agent_title: &str,
    agent_body: &str,
) -> PullRequest {
    PullRequest {
        repo: REPO_PLUGINS.into(),
        repo_name: "heiko-plugins".into(),
        head: "heiko/retry-after-3f2a91".into(),
        base: "main".into(),
        mergeable: true,
        summary: "1 file".into(),
        tests: None,
        title: plugins_title.into(),
        body: plugins_body.into(),
        commits: vec![PrCommit {
            title: "chore(plugins): retry helper".into(),
            added: 12,
            removed: 3,
        }],
        draft: false,
        keep_pushing: true,
        push_error: None,
        state: PrState::Draft,
        revisions: Revisions {
            revision: Some(REV_PLUGINS_A.into()),
            pushed: Some(REV_PLUGINS_A.into()),
            tests_on: None,
            checks_on: None,
        },
        siblings: vec![RepoPullRequest {
            repo: REPO_AGENT.into(),
            repo_name: "heiko-agent".into(),
            head: "heiko/retry-after-3f2a91".into(),
            base: "main".into(),
            mergeable: true,
            summary: "3 files over 6 turns".into(),
            tests: Some("14 tests passed".into()),
            title: agent_title.into(),
            body: agent_body.into(),
            commits: vec![PrCommit {
                title: "feat(heiko-ai): honor retry-after".into(),
                added: 42,
                removed: 8,
            }],
            draft: false,
            push_error: None,
            state: PrState::Draft,
            revisions: Revisions {
                revision: Some(REV_AGENT_A.into()),
                pushed: Some(REV_AGENT_A.into()),
                tests_on: Some(REV_AGENT_A.into()),
                checks_on: None,
            },
        }],
        local_bookmarks: Vec::new(),
    }
}

fn count_prepares(events: &[WorkspaceEvent], run_id: &RunId) -> usize {
    events
        .iter()
        .filter(|ev| {
            matches!(ev, WorkspaceEvent::PreparePullRequest { run } if run == run_id)
        })
        .count()
}

fn count_creates(events: &[WorkspaceEvent]) -> usize {
    events
        .iter()
        .filter(|ev| matches!(ev, WorkspaceEvent::CreatePullRequest { .. }))
        .count()
}

#[test]
fn client_review_draft_multi_repo_prepare_edit_resize_reopen_and_retry_refusal()
{
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_draft_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_finished_run("retry-after"))),
        1,
    );
    state.navigate_workspace(Route::PullRequest(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    assert!(button_by_label(&runner, "Write").is_some());
    assert_eq!(
        count_prepares(&runner.state_mut().take_workspace_events(), &run_id),
        0
    );

    // 1. Trigger PreparePullRequest once; redraw must not emit a second one.
    click_label(&mut runner, "Write");
    runner.settle();
    let write_events = runner.state_mut().take_workspace_events();
    assert_eq!(count_prepares(&write_events, &run_id), 1);
    assert_eq!(count_creates(&write_events), 0);
    assert!(has_text(&runner, "Writing pull request..."));
    assert!(button_by_label(&runner, "Write").is_none());

    // Redraw / resize while writing emits 0 additional PreparePullRequest events.
    runner.resize(900.0, 720.0);
    runner.settle();
    assert_eq!(
        count_prepares(&runner.state_mut().take_workspace_events(), &run_id),
        0
    );

    // 2. Host refuses prepare -> error shown, retry allowed via "Write again".
    runner.state_mut().apply_host_update(
        &HostUpdate::ShipFailed {
            run: run_id.clone(),
            error: "Draft generator refused: rate limit".into(),
        },
        2,
    );
    runner.settle();
    assert!(has_text(&runner, "Draft generator refused: rate limit"));
    assert!(button_by_label(&runner, "Write again").is_some());

    click_label(&mut runner, "Write again");
    runner.settle();
    let retry_events = runner.state_mut().take_workspace_events();
    assert_eq!(count_prepares(&retry_events, &run_id), 1);
    assert_eq!(count_creates(&retry_events), 0);

    // 3. Deliver multi-repo draft and verify exact per-repo view state.
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(multi_repo_draft(
                "Honor retry-after",
                "Respect 429 headers.",
                "Update plugin retries",
                "Align plugin backoff.",
            )),
        },
        3,
    );
    runner.settle();

    let captured = runner.state().with_workspace(|ws| {
        crate::shell::luau_root::review_draft::ReviewDraft::capture(ws).unwrap()
    });
    assert_eq!(captured.view.run, "retry-after");
    assert_eq!(captured.view.write_state, WriteState::Ready {});
    assert_eq!(captured.view.write_label, "Write again");
    assert_eq!(captured.view.repos.len(), 2);
    assert_eq!(captured.view.repos[0].repo, REPO_AGENT);
    assert_eq!(
        captured.view.repos[0].title_slot,
        title_slot_name("retry-after", REPO_AGENT)
    );
    assert_eq!(
        captured.view.repos[0].body_slot,
        body_slot_name("retry-after", REPO_AGENT)
    );
    assert_eq!(captured.view.repos[1].repo, REPO_PLUGINS);
    assert!(captured.view.repos.iter().all(|r| r.editable));

    // Stale Write binding is rejected.
    assert!(
        captured
            .view
            .bind(Action::Write {
                run: "retry-after".into(),
                revision: "stale-rev".into(),
                draft_revision: captured.view.draft_revision.clone(),
            })
            .is_none()
    );

    // 4. Edit both repositories' titles and bodies via native scoped inputs.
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

    // 5. Resize (phone -> desktop) and reopen route -> edits survive intact.
    runner.resize(390.0, 844.0);
    runner.settle();
    runner.resize(1280.0, 860.0);
    runner.settle();
    runner
        .state_mut()
        .navigate_workspace(Route::Run(run_id.clone()));
    runner.settle();
    runner
        .state_mut()
        .navigate_workspace(Route::PullRequest(run_id.clone()));
    runner.settle();

    assert_eq!(
        runner
            .state()
            .with_workspace(|ws| ws.pull_request_text(&run_id, REPO_AGENT)),
        Some((
            "Honor retry-after v2".into(),
            "Respect 429 headers. Cap at 60s.".into(),
        ))
    );
    assert_eq!(
        runner
            .state()
            .with_workspace(|ws| ws.pull_request_text(&run_id, REPO_PLUGINS)),
        Some((
            "Update plugin retries v2".into(),
            "Align plugin backoff. Add jitter.".into(),
        ))
    );
    assert_eq!(
        count_creates(&runner.state_mut().take_workspace_events()),
        0
    );

    // 6. Existing CreatePullRequest open handler receives exact edited text + sibling_edits.
    let open_events = runner
        .state_mut()
        .update_workspace(|ws| ((), ws.ship(&run_id, ShipIntent::Open)));
    let _ = open_events;
    let emitted = runner.state_mut().take_workspace_events();
    let created = emitted
        .into_iter()
        .find_map(|ev| match ev {
            WorkspaceEvent::CreatePullRequest {
                run,
                title,
                body,
                sibling_edits,
                ..
            } => Some((run, title, body, sibling_edits)),
            _ => None,
        })
        .expect("CreatePullRequest emitted by existing open handler");
    assert_eq!(created.0, run_id);
    assert_eq!(created.1, "Honor retry-after v2");
    assert_eq!(created.2, "Respect 429 headers. Cap at 60s.");
    assert_eq!(
        created.3,
        vec![PrDraftEdit {
            repo: REPO_PLUGINS.into(),
            title: "Update plugin retries v2".into(),
            body: "Align plugin backoff. Add jitter.".into(),
        }]
    );
}

#[test]
fn client_review_draft_reorder_repos_and_obsolete_prepare_response_preserve_edits()
 {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_review_draft_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_finished_run("retry-after"))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(multi_repo_draft(
                "Agent initial",
                "Agent body.",
                "Plugins initial",
                "Plugins body.",
            )),
        },
        2,
    );
    state.navigate_workspace(Route::PullRequest(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();
    runner.state_mut().take_workspace_events();

    // Edit both repos.
    type_into(&mut runner, &format!("pr-title-{REPO_AGENT}"), " [edited]");
    type_into(
        &mut runner,
        &format!("pr-body-{REPO_AGENT}"),
        " Keep agent.",
    );
    type_into(
        &mut runner,
        &format!("pr-title-{REPO_PLUGINS}"),
        " [edited]",
    );
    type_into(
        &mut runner,
        &format!("pr-body-{REPO_PLUGINS}"),
        " Keep plugins.",
    );

    // Deliver a reordered PullRequest with obsolete older draft text.
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: run_id.clone(),
            pr: Box::new(reordered_multi_repo_draft(
                "Obsolete plugins draft",
                "Stale plugins body",
                "Obsolete agent draft",
                "Stale agent body",
            )),
        },
        3,
    );
    runner.resize(760.0, 640.0);
    runner.settle();
    runner.resize(1280.0, 860.0);
    runner.settle();

    // Redraw and obsolete prepare delivery must not emit PreparePullRequest or CreatePullRequest.
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(count_prepares(&events, &run_id), 0);
    assert_eq!(count_creates(&events), 0);

    // Neither repo's edits were swapped or cleared.
    assert_eq!(
        runner
            .state()
            .with_workspace(|ws| ws.pull_request_text(&run_id, REPO_AGENT)),
        Some((
            "Agent initial [edited]".into(),
            "Agent body. Keep agent.".into(),
        ))
    );
    assert_eq!(
        runner
            .state()
            .with_workspace(|ws| ws.pull_request_text(&run_id, REPO_PLUGINS)),
        Some((
            "Plugins initial [edited]".into(),
            "Plugins body. Keep plugins.".into(),
        ))
    );
    assert_eq!(
        runner
            .state()
            .pr_inputs
            .get(&(run_id.clone(), REPO_AGENT.into()))
            .map(|i| (i.title.text.as_str(), i.body.text.as_str())),
        Some(("Agent initial [edited]", "Agent body. Keep agent."))
    );
    assert_eq!(
        runner
            .state()
            .pr_inputs
            .get(&(run_id.clone(), REPO_PLUGINS.into()))
            .map(|i| (i.title.text.as_str(), i.body.text.as_str())),
        Some(("Plugins initial [edited]", "Plugins body. Keep plugins."))
    );

    // Opening now supplies plugins as primary and agent in sibling_edits with exact edited texts.
    runner
        .state_mut()
        .update_workspace(|ws| ((), ws.ship(&run_id, ShipIntent::Open)));
    let emitted = runner.state_mut().take_workspace_events();
    let created = emitted
        .into_iter()
        .find_map(|ev| match ev {
            WorkspaceEvent::CreatePullRequest {
                title,
                body,
                sibling_edits,
                ..
            } => Some((title, body, sibling_edits)),
            _ => None,
        })
        .expect("CreatePullRequest emitted");
    assert_eq!(created.0, "Plugins initial [edited]");
    assert_eq!(created.1, "Plugins body. Keep plugins.");
    assert_eq!(
        created.2,
        vec![PrDraftEdit {
            repo: REPO_AGENT.into(),
            title: "Agent initial [edited]".into(),
            body: "Agent body. Keep agent.".into(),
        }]
    );
}
