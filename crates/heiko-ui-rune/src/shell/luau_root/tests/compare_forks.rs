use heiko_agent::tool::RunId;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{
        BranchCode,
        CodeState,
        DiffKind,
        DiffLine,
        FileChange,
        FileKind,
        FileStat,
        Item,
        RunStatus,
        RunView,
    },
    workspace::WorkspaceEvent,
};

use super::*;

const COMPARE_ROOT: &str = r#"
local ui = require("heiko").ui
local compare_forks = require("compare-forks")
return ui.root {
    id = "window",
    render = function(window, nav, body, children)
        if window.compare_forks then
            return compare_forks.render(window.compare_forks, window, nav, children)
        end
        return ui.stack({ body })
    end,
}
"#;

const REORDERED_CARDS_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root {
    id = "window",
    render = function(window, nav, body, children)
        local view = window.compare_forks
        if not view then
            return ui.stack({ body })
        end
        -- Intentionally render Fork card before Main card to verify presentation
        -- order never swaps run IDs on any decision.
        local items = {
            ui.text("Fork: " .. view.fork_card.title),
            ui.text("Main: " .. view.main_card.title),
        }
        if view.pending_confirm ~= nil then
            if view.has_confirm_slot and children["native/compare-forks-confirm"] then
                table.insert(items, children["native/compare-forks-confirm"])
            end
            table.insert(
                items,
                ui.button(
                    "Cancel drop",
                    nav.compare_forks({
                        kind = "cancel_drop",
                        main_id = view.main_id,
                        fork_id = view.fork_id,
                        revision = view.revision,
                    }),
                    "compare-cancel-drop"
                )
            )
        else
            table.insert(
                items,
                ui.button(
                    "Keep main",
                    nav.compare_forks({
                        kind = "keep_main",
                        main_id = view.main_id,
                        fork_id = view.fork_id,
                        revision = view.revision,
                    }),
                    "compare-keep-main"
                )
            )
            table.insert(
                items,
                ui.button(
                    "Keep fork",
                    nav.compare_forks({
                        kind = "keep_fork",
                        main_id = view.main_id,
                        fork_id = view.fork_id,
                        revision = view.revision,
                    }),
                    "compare-keep-fork"
                )
            )
            table.insert(
                items,
                ui.button(
                    "Drop fork",
                    nav.compare_forks({
                        kind = "request_drop_fork",
                        main_id = view.main_id,
                        fork_id = view.fork_id,
                        revision = view.revision,
                    }),
                    "compare-drop-fork"
                )
            )
        end
        return ui.stack(items)
    end,
}
"#;

const SWAPPED_IDS_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root {
    id = "window",
    render = function(window, nav, body)
        local view = window.compare_forks
        if not view then
            return ui.stack({ body })
        end
        return ui.stack({
            ui.button(
                "Swapped keep main",
                nav.compare_forks({
                    kind = "keep_main",
                    main_id = view.fork_id,
                    fork_id = view.main_id,
                    revision = view.revision,
                }),
                "compare-swapped-keep-main"
            ),
            ui.button(
                "Swapped keep fork",
                nav.compare_forks({
                    kind = "keep_fork",
                    main_id = view.fork_id,
                    fork_id = view.main_id,
                    revision = view.revision,
                }),
                "compare-swapped-keep-fork"
            ),
            ui.button(
                "Swapped drop fork",
                nav.compare_forks({
                    kind = "request_drop_fork",
                    main_id = view.fork_id,
                    fork_id = view.main_id,
                    revision = view.revision,
                }),
                "compare-swapped-drop-fork"
            ),
        })
    end,
}
"#;

const SYNTHETIC_CONFIRM_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root {
    id = "window",
    render = function(window, nav, body)
        local view = window.compare_forks
        if not view then
            return ui.stack({ body })
        end
        return ui.button(
            "Synthetic drop confirm",
            nav.compare_forks({
                kind = "confirm_drop",
                main_id = view.main_id,
                fork_id = view.fork_id,
                revision = view.revision,
            }),
            "compare-synthetic-confirm"
        )
    end,
}
"#;

fn install_compare_forks_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), COMPARE_ROOT.into()),
                (
                    "compare-forks".into(),
                    include_str!(
                        "../../../../../../client/default/src/compare-forks.luau"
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

fn install_inline_root(
    state: &mut RuneShellState,
    package: &str,
    source: &str,
) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new(package),
            [("client".into(), source.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn identical_run(id: &str) -> RunView {
    let mut run = RunView::new(
        RunId(id.into()),
        "Identical branch title",
        "coder",
        "gpt-6.2-sol",
    );
    run.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    run.turn = 3;
    run.items.push(Item::Text("Identical summary.".into()));
    run
}

fn sample_branch_code() -> BranchCode {
    BranchCode {
        main: vec![FileStat {
            path: "src/retry.rs".into(),
            kind: FileKind::Modified,
            added: 4,
            removed: 1,
        }],
        fork: vec![FileStat {
            path: "src/retry.rs".into(),
            kind: FileKind::Modified,
            added: 4,
            removed: 1,
        }],
        between: vec![FileChange {
            stat: FileStat {
                path: "src/retry.rs".into(),
                kind: FileKind::Modified,
                added: 2,
                removed: 2,
            },
            lines: vec![
                DiffLine {
                    kind: DiffKind::Removed,
                    text: "let delay = retry_after;".into(),
                },
                DiffLine {
                    kind: DiffKind::Added,
                    text: "let delay = backoff(attempt);".into(),
                },
            ],
            numbers: vec![10, 10],
        }],
    }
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

fn compare_handle(live: &Mutex<Live>, key: &str) -> Handle {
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

fn setup_compare_runner(
    width: f32,
    main_id: &str,
    fork_id: &str,
    extra_fork: Option<&str>,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = workspace(width);
    install_compare_forks_root(&mut state);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run(main_id))),
        0,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run(fork_id))),
        0,
    );
    if let Some(extra) = extra_fork {
        state.apply_host_update(
            &HostUpdate::Run(Box::new(identical_run(extra))),
            0,
        );
    }
    let main = RunId(main_id.into());
    let fork = RunId(fork_id.into());
    state.apply_host_update(
        &HostUpdate::BranchCode {
            main: main.clone(),
            fork: fork.clone(),
            code: CodeState::Ready(sample_branch_code()),
        },
        0,
    );
    // Navigate from main run into Compare so Back has route history.
    state.navigate_workspace(Route::Run(main.clone()));
    state.navigate_workspace(Route::Compare { main, fork });
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("compare forks root should be installed");
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_compare_forks_identical_text_decisions_confirm_drop_and_back_across_widths()
 {
    let (mut runner, live) =
        setup_compare_runner(1440.0, "run-main", "run-fork", None);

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
            "compare forks route should not fall back to legacy-root-body"
        );
    }

    // 1. Keep main targets exact main_id despite identical visible text.
    click_label(&mut runner, "Keep main");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::KeepBranch { run } => {
            assert_eq!(run.0.as_ref(), "run-main");
        }
        other => panic!("expected KeepBranch(run-main), got {other:?}"),
    }

    // 2. Keep fork targets exact fork_id despite identical visible text.
    click_label(&mut runner, "Keep fork");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::KeepBranch { run } => {
            assert_eq!(run.0.as_ref(), "run-fork");
        }
        other => panic!("expected KeepBranch(run-fork), got {other:?}"),
    }

    // 3. Drop fork opens trusted confirmation slot with zero events; Cancel closes it cleanly.
    click_label(&mut runner, "Drop fork");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(button_by_label(&runner, "Confirm drop fork").is_some());

    click_label(&mut runner, "Cancel drop");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(button_by_label(&runner, "Confirm drop fork").is_none());

    // 4. Reopen, resize to stacked phone layout (zero events), and confirm via trusted slot.
    click_label(&mut runner, "Drop fork");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "resizing to compact width must emit zero events"
    );
    assert!(button_by_label(&runner, "Confirm drop fork").is_some());

    runner.click("compare-confirm-drop-fork").unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::DropChild { run } => {
            assert_eq!(
                run.0.as_ref(),
                "run-fork",
                "DropChild must always target fork_id, never main_id"
            );
        }
        other => panic!("expected DropChild(run-fork), got {other:?}"),
    }
    assert!(button_by_label(&runner, "Confirm drop fork").is_none());

    // 5. Back returns to previous route history with zero decision events.
    click_label(&mut runner, "Back");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    let route = runner.state().with_workspace(|ws| ws.route().clone());
    assert_eq!(route, Route::Run(RunId("run-main".into())));
}

#[test]
fn client_compare_forks_reordered_cards_preserve_exact_run_ids() {
    let mut state = workspace(1440.0);
    install_inline_root(&mut state, "reordered-compare", REORDERED_CARDS_ROOT);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run("run-main"))),
        0,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run("run-fork"))),
        0,
    );
    state.navigate_workspace(Route::Compare {
        main: RunId("run-main".into()),
        fork: RunId("run-fork".into()),
    });
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    click_label(&mut runner, "Keep main");
    let main_ev = runner.state_mut().take_workspace_events();
    assert!(matches!(
        main_ev.as_slice(),
        [WorkspaceEvent::KeepBranch { run }] if run.0.as_ref() == "run-main"
    ));

    click_label(&mut runner, "Keep fork");
    let fork_ev = runner.state_mut().take_workspace_events();
    assert!(matches!(
        fork_ev.as_slice(),
        [WorkspaceEvent::KeepBranch { run }] if run.0.as_ref() == "run-fork"
    ));

    click_label(&mut runner, "Drop fork");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    runner.click("compare-confirm-drop-fork").unwrap();
    let drop_ev = runner.state_mut().take_workspace_events();
    assert!(matches!(
        drop_ev.as_slice(),
        [WorkspaceEvent::DropChild { run }] if run.0.as_ref() == "run-fork"
    ));
}

#[test]
fn client_compare_forks_rejects_swapped_ids_synthetic_confirm_and_stale_pair_changes()
 {
    // 1. Swap-ID mutation must fail to bind despite identical visible text.
    let mut swapped_state = workspace(1440.0);
    install_inline_root(
        &mut swapped_state,
        "swapped-compare",
        SWAPPED_IDS_ROOT,
    );
    swapped_state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run("run-main"))),
        0,
    );
    swapped_state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run("run-fork"))),
        0,
    );
    swapped_state.navigate_workspace(Route::Compare {
        main: RunId("run-main".into()),
        fork: RunId("run-fork".into()),
    });
    swapped_state.take_workspace_events();
    let mut swapped_runner =
        RuneScreenRunner::new(swapped_state, (1440.0, 900.0));
    swapped_runner.settle();
    assert!(button_by_label(&swapped_runner, "Swapped keep main").is_none());
    assert!(button_by_label(&swapped_runner, "Swapped keep fork").is_none());
    assert!(button_by_label(&swapped_runner, "Swapped drop fork").is_none());
    assert!(
        swapped_runner
            .state_mut()
            .take_workspace_events()
            .is_empty()
    );

    // 2. Synthetic confirm payload must fail to bind and emit zero events.
    let mut hostile_state = workspace(1440.0);
    install_inline_root(
        &mut hostile_state,
        "hostile-compare",
        SYNTHETIC_CONFIRM_ROOT,
    );
    hostile_state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run("run-main"))),
        0,
    );
    hostile_state.apply_host_update(
        &HostUpdate::Run(Box::new(identical_run("run-fork"))),
        0,
    );
    hostile_state.navigate_workspace(Route::Compare {
        main: RunId("run-main".into()),
        fork: RunId("run-fork".into()),
    });
    hostile_state.take_workspace_events();
    let mut hostile_runner =
        RuneScreenRunner::new(hostile_state, (1440.0, 900.0));
    hostile_runner.settle();
    assert!(
        button_by_label(&hostile_runner, "Synthetic drop confirm").is_none()
    );
    assert!(
        hostile_runner
            .state_mut()
            .take_workspace_events()
            .is_empty()
    );

    // 3. Child changed before confirming -> stale confirm and stale handle emit zero events.
    let (mut runner, live) = setup_compare_runner(
        1440.0,
        "run-main",
        "run-fork",
        Some("run-fork-2"),
    );
    let stale_keep_fork = compare_handle(&live, "compare-keep-fork");
    click_label(&mut runner, "Drop fork");
    assert!(button_by_label(&runner, "Confirm drop fork").is_some());

    runner.state_mut().navigate_workspace(Route::Compare {
        main: RunId("run-main".into()),
        fork: RunId("run-fork-2".into()),
    });
    runner.state_mut().take_workspace_events();
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_keep_fork);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale KeepFork handle after child change must emit zero events"
    );
    runner.invalidate();
    runner.settle();
    assert!(
        button_by_label(&runner, "Confirm drop fork").is_none(),
        "child change must clear previous drop confirmation slot"
    );

    // 4. Fork removed/dropped before confirming -> confirm clears and emits zero events.
    click_label(&mut runner, "Drop fork");
    assert!(button_by_label(&runner, "Confirm drop fork").is_some());
    runner.state_mut().apply_host_update(
        &HostUpdate::Dropped {
            run: RunId("run-fork-2".into()),
            result: Ok(()),
        },
        0,
    );
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();
    assert!(
        button_by_label(&runner, "Confirm drop fork").is_none(),
        "dropped fork must invalidate confirmation slot"
    );
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "dropped fork must never accidentally drop main or emit duplicate events"
    );
}
