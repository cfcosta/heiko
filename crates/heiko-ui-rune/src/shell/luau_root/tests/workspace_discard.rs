use std::collections::BTreeMap;

use heiko_ui_data::diff::ChangeKind;
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceDirtyFile,
        ProjectWorkspaceIntent,
        ProjectWorkspaceSnapshot,
        WorkspaceRepoEditIdentity,
    },
    route::Route,
};

use super::*;

const DISCARD_ROOT: &str = r#"
local ui = require("heiko").ui
local workspace_discard = require("workspace-discard")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.workspace_discard then
        return workspace_discard.render(window.workspace_discard, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const SYNTHETIC_CONFIRM_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    if window.workspace_discard then
        return ui.button(
            "Synthetic confirm",
            nav.workspace_discard({
                kind = "confirm_discard",
                project = window.workspace_discard.project,
                snapshot_revision = window.workspace_discard.snapshot_revision,
            }),
            "ws-btn-synthetic-confirm"
        )
    end
    return ui.stack({ body })
end }
"#;

fn install_workspace_discard_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), DISCARD_ROOT.into()),
                (
                    "workspace-discard".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-discard.luau"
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

fn multi_repo_snapshot(
    project: &str,
    revision: u64,
    api_wc: &str,
    web_wc: &str,
    dirty_files: Vec<ProjectWorkspaceDirtyFile>,
    user_commits_above_megamerge: usize,
) -> ProjectWorkspaceSnapshot {
    let dirty_added = dirty_files.iter().map(|f| f.added).sum();
    let dirty_removed = dirty_files.iter().map(|f| f.removed).sum();
    let mut repo_edit_identities = BTreeMap::new();
    repo_edit_identities.insert(
        "api".into(),
        WorkspaceRepoEditIdentity {
            megamerge_commit_id: "mm-api-1".into(),
            wc_commit_id: api_wc.into(),
            user_commits_above_megamerge,
        },
    );
    repo_edit_identities.insert(
        "web".into(),
        WorkspaceRepoEditIdentity {
            megamerge_commit_id: "mm-web-1".into(),
            wc_commit_id: web_wc.into(),
            user_commits_above_megamerge: 0,
        },
    );
    ProjectWorkspaceSnapshot {
        project: project.into(),
        revision,
        repo_names: vec!["api".into(), "web".into()],
        dirty_files,
        dirty_added,
        dirty_removed,
        user_commits_above_megamerge,
        repo_edit_identities,
        ..Default::default()
    }
}

fn multi_repo_dirty_files() -> Vec<ProjectWorkspaceDirtyFile> {
    vec![
        ProjectWorkspaceDirtyFile {
            repo: "api".into(),
            path: "src/retry.rs".into(),
            kind: ChangeKind::Modified,
            added: 8,
            removed: 2,
            diff: None,
        },
        ProjectWorkspaceDirtyFile {
            repo: "web".into(),
            path: "src/app.ts".into(),
            kind: ChangeKind::Added,
            added: 12,
            removed: 0,
            diff: None,
        },
    ]
}

fn discard_handle(live: &Mutex<Live>, key: &str) -> Handle {
    let live = live.lock().unwrap();
    let current = live.rendered.as_ref().unwrap();
    live.registry
        .handle(
            current.mount,
            &heiko_ui_client::binding::LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .unwrap()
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

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
    })
}

fn setup_runner(
    width: f32,
    snap: ProjectWorkspaceSnapshot,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = workspace(width);
    install_workspace_discard_root(&mut state);
    state.navigate_workspace(Route::Workspace);
    state.apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("workspace discard root should be installed");
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_workspace_discard_offer_cancel_reopen_confirm_multi_repo_and_compact()
{
    let snap = multi_repo_snapshot(
        "work",
        1,
        "wc-api-1",
        "wc-web-1",
        multi_repo_dirty_files(),
        1,
    );
    let expected_scope = snap.discard_scope();
    let (mut runner, live) = setup_runner(1440.0, snap);

    // Active owner is heiko-default-root/window with zero legacy fallback and zero initial events.
    assert!(runner.state_mut().take_workspace_events().is_empty());
    let ActiveRoot::Installed { id, .. } = &runner.state().window_root else {
        panic!("expected installed Luau root");
    };
    assert_eq!(id.package.as_str(), "heiko-default-root");
    assert_eq!(id.contribution.as_str(), "window");
    {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        assert!(
            !super::frame_has_key(
                rendered.frame.plan.root(),
                "legacy-root-body"
            ),
            "workspace discard route should not fall back to legacy-root-body"
        );
    }

    // 1. Open discard prompt via Luau Offer action -> zero events, trusted confirm slot mounted.
    click_label(&mut runner, "Discard");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(has_text(
        &runner,
        "Discard 2 files across 2 repositories and 1 saved change?"
    ));
    assert!(has_text(&runner, "api/src/retry.rs"));
    assert!(has_text(&runner, "web/src/app.ts"));
    assert!(button_by_label(&runner, "Confirm discard").is_some());

    // 2. Cancel via Luau Cancel action -> zero events, trusted confirm slot unmounted.
    click_label(&mut runner, "Cancel discard");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(button_by_label(&runner, "Confirm discard").is_none());
    assert!(button_by_label(&runner, "Discard").is_some());

    // 3. Reopen, resize to compact phone width (zero events), and confirm via trusted native slot.
    click_label(&mut runner, "Discard");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "resizing to compact width must emit zero events"
    );
    assert!(button_by_label(&runner, "Confirm discard").is_some());

    runner.click("ws-btn-confirm-discard").unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::DiscardWorkspaceEdits { project, expected } => {
            assert_eq!(project.0, "work");
            assert_eq!(expected.as_ref(), Some(&expected_scope));
        }
        other => panic!("expected DiscardWorkspaceEdits, got {other:?}"),
    }
    assert!(button_by_label(&runner, "Confirm discard").is_none());
}

#[test]
fn client_workspace_discard_revalidates_on_added_file_or_changed_revision_and_blocks_synthetic_confirm()
 {
    let snap1 = multi_repo_snapshot(
        "work",
        1,
        "wc-api-1",
        "wc-web-1",
        multi_repo_dirty_files(),
        1,
    );
    let (mut runner, live) = setup_runner(1440.0, snap1);

    // Open prompt on rev 1, capture stale Cancel handle, then add a file in rev 2.
    click_label(&mut runner, "Discard");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(button_by_label(&runner, "Confirm discard").is_some());
    let stale_cancel = discard_handle(&live, "ws-btn-cancel-discard");

    let mut files_with_added = multi_repo_dirty_files();
    files_with_added.push(ProjectWorkspaceDirtyFile {
        repo: "web".into(),
        path: "src/extra.ts".into(),
        kind: ChangeKind::Added,
        added: 4,
        removed: 0,
        diff: None,
    });
    let snap2 = multi_repo_snapshot(
        "work",
        2,
        "wc-api-1",
        "wc-web-1",
        files_with_added.clone(),
        1,
    );
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap2)), 0);
    // Stale ConfirmDiscard or stale Cancel handle must discard nothing.
    runner
        .state_mut()
        .dispatch_project_workspace(ProjectWorkspaceIntent::ConfirmDiscard);
    live.lock().unwrap().press(runner.state_mut(), stale_cancel);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "added file after prompt opened must reject stale confirmation"
    );
    runner.invalidate();
    runner.settle();
    assert!(button_by_label(&runner, "Confirm discard").is_none());
    assert!(has_text(
        &runner,
        "Your changes updated — review the latest changes before discarding."
    ));

    // Reopen on rev 2, then mutate repo wc_commit_id in rev 3 with identical files.
    click_label(&mut runner, "Discard");
    assert!(button_by_label(&runner, "Confirm discard").is_some());
    let snap3 = multi_repo_snapshot(
        "work",
        3,
        "wc-api-2",
        "wc-web-1",
        files_with_added,
        1,
    );
    let expected_scope_3 = snap3.discard_scope();
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap3)), 0);
    runner
        .state_mut()
        .dispatch_project_workspace(ProjectWorkspaceIntent::ConfirmDiscard);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "mutated repo revision after prompt opened must reject stale confirmation"
    );
    runner.invalidate();
    runner.settle();
    assert!(button_by_label(&runner, "Confirm discard").is_none());
    assert!(has_text(
        &runner,
        "Your changes updated — review the latest changes before discarding."
    ));

    // Reopen on rev 3 and double-tap confirmation -> emits exactly one DiscardWorkspaceEdits.
    click_label(&mut runner, "Discard");
    assert!(button_by_label(&runner, "Confirm discard").is_some());
    runner.click("ws-btn-confirm-discard").unwrap();
    // Second tap / repeat ConfirmDiscard before reopening must be a no-op.
    runner
        .state_mut()
        .dispatch_project_workspace(ProjectWorkspaceIntent::ConfirmDiscard);
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events.len(),
        1,
        "double-tap must not emit duplicate discards"
    );
    match &events[0] {
        WorkspaceEvent::DiscardWorkspaceEdits { project, expected } => {
            assert_eq!(project.0, "work");
            assert_eq!(expected.as_ref(), Some(&expected_scope_3));
        }
        other => panic!("expected DiscardWorkspaceEdits, got {other:?}"),
    }

    // Synthetic Luau confirm action must be rejected by the client contract and emit zero events.
    let mut hostile_state = workspace(1440.0);
    let hostile_root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("hostile-discard-root"),
            [("client".into(), SYNTHETIC_CONFIRM_ROOT.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    hostile_state.install_local_root(hostile_root).unwrap();
    hostile_state.navigate_workspace(Route::Workspace);
    hostile_state.apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(multi_repo_snapshot(
            "work",
            4,
            "wc-api-3",
            "wc-web-1",
            multi_repo_dirty_files(),
            1,
        ))),
        0,
    );
    hostile_state.take_workspace_events();
    let mut hostile_runner =
        RuneScreenRunner::new(hostile_state, (1440.0, 900.0));
    hostile_runner.settle();
    assert!(
        button_by_label(&hostile_runner, "Synthetic confirm").is_none(),
        "synthetic Luau confirm action must not bind or render a live confirm button"
    );
    assert!(
        hostile_runner
            .state_mut()
            .take_workspace_events()
            .is_empty(),
        "synthetic Luau confirm must emit zero WorkspaceEvents"
    );
}
