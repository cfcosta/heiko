use std::collections::BTreeMap;

use heiko_crdt::dot::DotContext;
use heiko_ui_client::plan::MAX_VIRTUAL_ROWS;
use heiko_ui_state::{
    class_b::{ClassBMerkle, run_item_key},
    phones::PhoneUp,
    view::Item,
    workspace::{WorkspaceEvent, headless::MerkleOutcome},
};

use super::*;

const SCROLLER: &str = "client-list-run-transcript";
const ROW_HEIGHT: usize = 56;

const ROOT: &str = r#"
local ui = require("heiko").ui
local run_header = require("run-header")
local transcript_page = require("transcript-page")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.run_chrome then
        local run_body = if window.transcript_page and window.run_chrome.available
            then transcript_page.render(window.transcript_page, window, nav, children)
            else body
        return run_header.render(window.run_chrome, window, nav, run_body, children)
    end
    return ui.stack({ body })
end }
"#;

fn install_transcript_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), ROOT.into()),
                (
                    "run-header".into(),
                    include_str!(
                        "../../../../../../client/default/src/run-header.luau"
                    )
                    .into(),
                ),
                (
                    "transcript-page".into(),
                    include_str!(
                        "../../../../../../client/default/src/transcript-page.luau"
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

fn current(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed root");
    };
    Arc::clone(live)
}

fn find_button(runner: &RuneScreenRunner, label: &str) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn has_text(runner: &RuneScreenRunner, expected: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| !el.exiting && el.text.as_deref() == Some(expected))
}

fn relative_top(runner: &RuneScreenRunner, label: &str) -> f32 {
    let viewport = runner
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(SCROLLER))
        .expect("transcript scroller");
    let row = find_button(runner, label)
        .unwrap_or_else(|| panic!("missing visible row {label:?}"));
    row.rect[1] - viewport.rect[1]
}

fn assert_bounded_reads(runner: &RuneScreenRunner, max_reads: usize) {
    let live = current(runner);
    let live = live.lock().unwrap();
    let page = live
        .input
        .as_ref()
        .and_then(|input| input.transcript_page.as_ref())
        .expect("transcript_page input");
    assert!(
        page.items_read <= max_reads,
        "expected bounded reads <= {max_reads}, got {}",
        page.items_read
    );
    assert!(
        page.page.rows.len() <= MAX_VIRTUAL_ROWS,
        "expected <= {MAX_VIRTUAL_ROWS} projected rows, got {}",
        page.page.rows.len()
    );
}

#[test]
fn client_transcript_page_10k_scroll_prepend_stream_resize_replica_repair_and_actions()
 {
    let mut state = workspace(1280.0);
    let mut repo = heiko_ui_state::catalog::Repo::new("work", "/work");
    repo.trunk = Some("main".into());
    let repo_id = repo.id.clone();
    state.apply_host_update(
        &HostUpdate::catalog(heiko_ui_state::catalog::Catalog {
            repos: vec![repo],
            projects: vec![heiko_ui_state::catalog::Project::new(
                "work",
                "Work",
                [repo_id],
            )],
            ..Default::default()
        }),
        0,
    );

    let mut run =
        RunView::new(RunId("run-10k".into()), "Large run", "coder", "model")
            .in_project("work", "work");
    for i in 0..10_000 {
        if i == 5002 {
            run.items.push(Item::TurnEnd { turn: 1 });
        } else {
            run.items.push(Item::Text(format!("SYNTH-ITEM-{i}")));
        }
    }
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(RunId("run-10k".into())));
    install_transcript_root(&mut state);
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Assert active contribution owner.
    assert!(matches!(
        &runner.state().window_root,
        ActiveRoot::Installed { id, .. }
            if id.package.as_str() == "heiko-default-root"
                && id.contribution.as_str() == "window"
    ));

    // Initial load follows tail and keeps reads bounded.
    assert_bounded_reads(&runner, MAX_VIRTUAL_ROWS + 4);
    assert!(
        find_button(&runner, "SYNTH-ITEM-9999").is_some(),
        "initial follow-tail should show final item"
    );

    // Scroll to the middle (around item 5000).
    let middle_index = 5000usize;
    runner.scroll_to_y(SCROLLER, (middle_index * ROW_HEIGHT + 13) as f32);
    assert_bounded_reads(&runner, MAX_VIRTUAL_ROWS + 4);

    // Select item 5001 and record its offset relative to the scroller.
    let target_label = "SYNTH-ITEM-5001";
    let select_btn =
        find_button(&runner, target_label).expect("middle item visible");
    let select_key = select_btn.key.clone().expect("select button key");
    runner.click(&select_key).unwrap();
    let selected_after =
        find_button(&runner, target_label).expect("selected item visible");
    assert!(selected_after.item_selected, "clicked row must be selected");
    let offset_before = relative_top(&runner, target_label);

    // Click Fork on the TurnEnd checkpoint at index 5002 -> exact Fork event.
    runner.state_mut().take_workspace_events();
    let fork_btn = find_button(&runner, "Fork here").expect("fork button");
    let fork_key = fork_btn.key.expect("fork key");
    runner.click(&fork_key).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Fork { run, turn, .. }
                if run.0.as_ref() == "run-10k" && *turn == Some(1)
        )),
        "expected exact WorkspaceEvent::Fork for run-10k turn 1, got {events:?}"
    );

    // Prepend 25 older history items while anchored in the middle.
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-10k")
            .unwrap();
        let mut older: Vec<Item> = (0..25)
            .map(|i| Item::Text(format!("OLDER-HISTORY-{i}")))
            .collect();
        older.append(&mut run.items);
        run.items = older;
        ((), Vec::new())
    });
    runner.invalidate();
    runner.settle();
    assert_bounded_reads(&runner, MAX_VIRTUAL_ROWS + 64);
    let after_prepend = find_button(&runner, target_label)
        .expect("selected item stays visible after prepend");
    assert!(
        after_prepend.item_selected,
        "selected item remains selected after prepend"
    );
    let offset_after_prepend = relative_top(&runner, target_label);
    assert!(
        (offset_after_prepend - offset_before).abs() <= 1.0,
        "offset drifted after prepend: before={offset_before}, after={offset_after_prepend}"
    );

    // Stream a new item at the tail while reading earlier messages.
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-10k")
            .unwrap();
        run.items.push(Item::Text("STREAMED-FINAL-ITEM".into()));
        ((), Vec::new())
    });
    runner.invalidate();
    runner.settle();
    assert_bounded_reads(&runner, MAX_VIRTUAL_ROWS + 4);
    let after_stream = find_button(&runner, target_label)
        .expect("selected item stays visible after streaming at tail");
    assert!(after_stream.item_selected);
    let offset_after_stream = relative_top(&runner, target_label);
    assert!(
        (offset_after_stream - offset_before).abs() <= 1.0,
        "offset drifted after stream: before={offset_before}, after={offset_after_stream}"
    );

    // Resize viewport -> selected item and offset stay unchanged.
    runner.resize(900.0, 640.0);
    assert_bounded_reads(&runner, MAX_VIRTUAL_ROWS + 4);
    let after_resize = find_button(&runner, target_label)
        .expect("selected item stays visible after resize");
    assert!(after_resize.item_selected);
    let offset_after_resize = relative_top(&runner, target_label);
    assert!(
        (offset_after_resize - offset_before).abs() <= 1.0,
        "offset drifted after resize: before={offset_before}, after={offset_after_resize}"
    );

    // Drop one leaf (item 5001, now at index 5026 after 25 prepends) in
    // ClassBMerkle and verify pending gap + incomplete history.
    let dropped_index = 5026usize;
    let (host_merkle, host_root, next_gen) =
        runner.state().with_workspace(|ws| {
            let host_merkle =
                ClassBMerkle::from_synced(&ws.synced, &BTreeMap::new());
            let host_root =
                host_merkle.root_digest(&ws.synced.crdt, &DotContext::new());
            (host_merkle, host_root, ws.confirmed_generation() + 1)
        });
    let mut partial = host_merkle.clone();
    let dropped_key = run_item_key(&RunId("run-10k".into()), dropped_index);
    assert!(partial.runs.remove(&dropped_key));
    let current_gen = runner
        .state()
        .with_workspace(|ws| ws.confirmed_generation());
    runner.state_mut().transcript_merkle = Some((current_gen, partial));
    runner.invalidate();
    runner.settle();

    {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let page = &live
            .input
            .as_ref()
            .unwrap()
            .transcript_page
            .as_ref()
            .unwrap()
            .page;
        assert!(!page.complete, "dropped leaf cannot masquerade as complete");
        assert!(page.missing_count >= 1);
    }
    assert!(has_text(&runner, "Loading message…"));
    assert!(find_button(&runner, target_label).is_none());

    // Repair the dropped leaf through the real ClassBMerkle replica path:
    // mutate local workspace's item so root_digest differs from host_root,
    // then run reconcile_heartbeat -> answer_probe -> apply_merkle_reply ->
    // answer_fetch -> apply_merkle_put until MerkleOutcome::Published.
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-10k")
            .unwrap();
        run.items[dropped_index] = Item::Text("CORRUPT-BEFORE-REPAIR".into());
        ((), Vec::new())
    });
    let published = runner.state_mut().update_workspace(|ws| {
        let mut ups = ws.reconcile_heartbeat(next_gen, &host_root);
        let mut outcome = MerkleOutcome::Progressed;
        let mut guard = 0usize;
        while !ups.is_empty() && guard < 64 {
            guard += 1;
            let batch = std::mem::take(&mut ups);
            for up in batch {
                match up {
                    PhoneUp::MerkleProbe {
                        generation,
                        domain,
                        target_root,
                        prefixes,
                    } => {
                        let answers =
                            host_merkle.answer_probe(domain, &prefixes);
                        let applied = ws.apply_merkle_reply(
                            generation,
                            domain,
                            target_root,
                            &answers,
                            10,
                        );
                        outcome = applied.outcome;
                        ups.extend(applied.ups);
                    }
                    PhoneUp::MerkleFetch {
                        generation,
                        domain,
                        target_root,
                        keys,
                    } => {
                        let (entries, deleted) =
                            host_merkle.answer_fetch(domain, &keys);
                        let applied = ws.apply_merkle_put(
                            generation,
                            domain,
                            target_root,
                            entries,
                            &[],
                            &deleted,
                            11,
                        );
                        outcome = applied.outcome;
                        ups.extend(applied.ups);
                    }
                    _ => {}
                }
            }
        }
        (outcome, Vec::new())
    });
    assert_eq!(published, MerkleOutcome::Published);
    runner.invalidate();
    runner.settle();

    {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let page = &live
            .input
            .as_ref()
            .unwrap()
            .transcript_page
            .as_ref()
            .unwrap()
            .page;
        assert!(page.is_complete_history(), "repaired replica is complete");
        assert_eq!(page.missing_count, 0);
    }
    assert!(
        find_button(&runner, target_label).is_some(),
        "repaired leaf content is visible again"
    );

    // Reachable final item: jump to latest (or scroll to bottom) reaches
    // STREAMED-FINAL-ITEM.
    let jump_btn =
        find_button(&runner, "Jump to latest").expect("Jump to latest button");
    let jump_key = jump_btn.key.expect("jump key");
    runner.click(&jump_key).unwrap();
    runner.scroll_to_y(SCROLLER, (10_026 * ROW_HEIGHT) as f32);
    assert_bounded_reads(&runner, MAX_VIRTUAL_ROWS + 4);
    assert!(
        find_button(&runner, "STREAMED-FINAL-ITEM").is_some(),
        "newly streamed final item must be reachable"
    );
}

#[test]
fn client_transcript_page_rejects_old_run_page_index_mutation_incomplete_history_and_whole_run_copy()
 {
    let mut state = workspace(1280.0);
    let mut repo = heiko_ui_state::catalog::Repo::new("work", "/work");
    repo.trunk = Some("main".into());
    let repo_id = repo.id.clone();
    state.apply_host_update(
        &HostUpdate::catalog(heiko_ui_state::catalog::Catalog {
            repos: vec![repo],
            projects: vec![heiko_ui_state::catalog::Project::new(
                "work",
                "Work",
                [repo_id],
            )],
            ..Default::default()
        }),
        0,
    );

    let mut run_a =
        RunView::new(RunId("run-a".into()), "Run Alpha", "coder", "model")
            .in_project("work", "work");
    run_a.items = vec![
        Item::Text("ALPHA-0".into()),
        Item::Text("ALPHA-1".into()),
        Item::Text("ALPHA-2".into()),
    ];
    let mut run_b =
        RunView::new(RunId("run-b".into()), "Run Beta", "coder", "model")
            .in_project("work", "work");
    run_b.items = vec![
        Item::Text("BETA-0".into()),
        Item::Text("BETA-1".into()),
        Item::Text("BETA-2".into()),
    ];
    state.apply_host_update(&HostUpdate::Run(Box::new(run_a)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_b)), 2);
    state.navigate_workspace(Route::Run(RunId("run-a".into())));
    install_transcript_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));
    assert!(find_button(&runner, "ALPHA-1").is_some());

    // Capture a live handle and binding from run-a (index 1).
    let (stale_run_a_handle, stale_run_a_binding) = {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let rendered = live.rendered.as_ref().unwrap();
        let page = &live
            .input
            .as_ref()
            .unwrap()
            .transcript_page
            .as_ref()
            .unwrap()
            .page;
        let row_1_id = page.rows[1].id.clone();
        let binding = page
            .bind(heiko_ui_client::transcript_page::Action::Select {
                item: row_1_id.clone(),
            })
            .expect("run-a row 1 binding");
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(control, effect)| {
                matches!(effect, Effect::TranscriptPage(b) if b == &binding)
                    .then_some(control)
            })
            .expect("run-a row 1 control");
        (
            live.registry.handle(rendered.mount, control).unwrap(),
            binding,
        )
    };

    // Switch to run-b.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-b".into())));
    runner.invalidate();
    runner.settle();

    // No stale text from run-a; run-a's binding and handle are rejected.
    assert!(find_button(&runner, "ALPHA-1").is_none());
    assert!(find_button(&runner, "BETA-1").is_some());
    {
        let live = current(&runner);
        let mut live = live.lock().unwrap();
        let page = live
            .input
            .as_ref()
            .unwrap()
            .transcript_page
            .as_ref()
            .unwrap();
        assert_eq!(page.page.run, "run-b");
        assert!(
            !page.admits(&stale_run_a_binding),
            "old page binding from run-a must be rejected on run-b"
        );
        live.activate(runner.state_mut(), stale_run_a_handle, Source::Pointer);
        assert!(
            live.transcript_selected.is_none(),
            "stale run-a handle must not select anything on run-b"
        );
    }

    // Select BETA-1 (numeric index 1) and capture its live handle.
    let beta_1_key = find_button(&runner, "BETA-1").unwrap().key.unwrap();
    runner.click(&beta_1_key).unwrap();
    assert!(find_button(&runner, "BETA-1").unwrap().item_selected);
    let stale_index_handle = {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let rendered = live.rendered.as_ref().unwrap();
        let page = &live
            .input
            .as_ref()
            .unwrap()
            .transcript_page
            .as_ref()
            .unwrap()
            .page;
        let row_1_id = page.rows[1].id.clone();
        let binding = page
            .bind(heiko_ui_client::transcript_page::Action::Select {
                item: row_1_id,
            })
            .unwrap();
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(control, effect)| {
                matches!(effect, Effect::TranscriptPage(b) if b == &binding)
                    .then_some(control)
            })
            .unwrap();
        live.registry.handle(rendered.mount, control).unwrap()
    };

    // Change the item at the exact same numeric index 1 ("BETA-1" -> "BETA-1-REPLACED").
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-b")
            .unwrap();
        run.items[1] = Item::Text("BETA-1-REPLACED".into());
        ((), Vec::new())
    });
    runner.invalidate();
    runner.settle();

    assert!(
        find_button(&runner, "BETA-1").is_none(),
        "old text at index 1 must not linger"
    );
    let replaced = find_button(&runner, "BETA-1-REPLACED")
        .expect("new text at index 1 must render");
    assert!(
        !replaced.item_selected,
        "selection bound to old logical identity must not highlight replaced item at same index"
    );
    {
        let live = current(&runner);
        live.lock().unwrap().activate(
            runner.state_mut(),
            stale_index_handle,
            Source::Pointer,
        );
    }
    runner.invalidate();
    runner.settle();
    assert!(
        !find_button(&runner, "BETA-1-REPLACED")
            .unwrap()
            .item_selected,
        "stale click handle for old item at index 1 must be rejected"
    );

    // Whole-run Lua copy must fail the read counter / child limit.
    let eager_source = r#"
        local ui = require("heiko").ui
        return ui.root { id = "window", render = function()
            local rows = {}
            for i = 1, 201 do
                rows[i] = ui.text("whole-run-copy-" .. tostring(i))
            end
            return ui.stack(rows)
        end }
    "#;
    let eager_root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("eager-transcript"),
            [("client".into(), eager_source.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    let err = eager_root
        .render(&serde_json::json!({}))
        .err()
        .expect("whole-run Lua copy must fail");
    assert!(err.message.contains("child limit"), "{err:?}");
}
