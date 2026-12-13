use heiko_crdt::dot::ReplicaId;
use heiko_ui_data::diff::{ChangeKind, DiffKind, FileDiff, Hunk, HunkLine};
use heiko_ui_state::{
    pairing::ClientScope,
    project_workspace::{
        ProjectWorkspaceCombinedFile,
        ProjectWorkspaceIntent,
        ProjectWorkspaceSnapshot,
    },
};

use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, _, _, slots)
    local other = ui.text("Workspace toolbar")
    local descriptor = window.native_diff
    if not descriptor then return other end
    assert(descriptor.repo == nil and descriptor.path == nil and descriptor.revision == nil)
    local surface = slots[descriptor.slot]
    if window.viewport.width < 700 then
        return ui.stack({ other, ui.row({ surface }) })
    end
    return ui.row({ ui.stack({ surface }), other })
end }
"#;
const PATH: &str = "receipt-table.txt";
const REPO: &str = "docs";

fn key(revision: u64) -> (String, String) {
    ("base".into(), format!("revision-{revision}"))
}

fn refresh(state: &mut RuneShellState, revision: u64) {
    state.apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision,
            repo_names: vec![REPO.into()],
            repo_revisions: [(REPO.into(), key(revision))].into(),
            combined_files: vec![ProjectWorkspaceCombinedFile {
                repo: REPO.into(),
                path: PATH.into(),
                kind: ChangeKind::Added,
                added: 240,
                removed: 0,
                touched_by: Vec::new(),
            }],
            ..Default::default()
        })),
        0,
    );
}

fn deliver(state: &mut RuneShellState, revision: u64, oversized: bool) {
    let mut lines = (1..=240)
        .map(|number| HunkLine {
            kind: DiffKind::Added,
            old: None,
            new: Some(number),
            text: format!(
                "Actual receipt line {number:03} at revision {revision}"
            ),
        })
        .collect::<Vec<_>>();
    if oversized {
        lines[0].text = "x".repeat(512 * 1024 + 1);
    }
    state.apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: "work".into(),
            repo: REPO.into(),
            path: PATH.into(),
            diff_key: key(revision),
            diff: Some(FileDiff {
                path: PATH.into(),
                kind: ChangeKind::Added,
                added: lines.len(),
                removed: 0,
                binary: false,
                old_mode: None,
                new_mode: None,
                truncated: false,
                hunks: vec![Hunk {
                    header: "@@ -0,0 +1,240 @@".into(),
                    lines,
                }],
            }),
            error: None,
        },
        0,
    );
}

fn start(source: &str, width: f32) -> RuneScreenRunner {
    let mut state = workspace(width);
    state.navigate_workspace(Route::Workspace);
    refresh(&mut state, 1);
    state.update_workspace(|workspace| {
        (
            (),
            workspace.project_workspace_intent(
                "work".into(),
                ProjectWorkspaceIntent::SelectFile(Some((
                    REPO.into(),
                    PATH.into(),
                ))),
            ),
        )
    });
    deliver(&mut state, 1, false);
    state.take_workspace_events();
    let mut roots = Roots::default();
    roots
        .register_luau(
            identity("native-diff"),
            1,
            [("client".to_owned(), source.to_owned())].into(),
            "client".to_owned(),
        )
        .unwrap();
    RuneScreenRunner::with_root(
        state,
        (width, 844.),
        &roots,
        &choice("native-diff"),
    )
    .unwrap()
}

fn region(runner: &RuneScreenRunner) -> ElementInfo {
    let matches = runner
        .elements()
        .into_iter()
        .filter(|el| {
            !el.exiting
                && el.role == "region"
                && el.label.as_deref() == Some("Diff for receipt-table.txt")
        })
        .collect::<Vec<_>>();
    let [region] = matches
        .try_into()
        .ok()
        .expect("exactly one native diff region");
    region
}

fn line(runner: &RuneScreenRunner, value: &str) -> ElementInfo {
    runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.text.as_deref() == Some(value))
        .unwrap_or_else(|| panic!("diff's native text {value:?} missing"))
}

fn shown(runner: &RuneScreenRunner, value: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting && el.text.as_deref() == Some(value) && el.visible[3] > 0.
    })
}

fn repaint(runner: &mut RuneScreenRunner) {
    runner.invalidate();
    runner.settle();
}

fn keypress(runner: &mut RuneScreenRunner, key: Key) {
    runner.send_key(KeyEvent {
        key,
        mods: Mods::default(),
    });
}

#[test]
fn client_native_surface_copies_selected_diff_text_through_rune() {
    let mut runner = start(ROOT, 1200.);
    let board = rune::clipboard::memory();
    runner.use_clipboard(&board);
    let text = line(&runner, "Actual receipt line 001 at revision 1");
    let [x, y, _, height] = text.rect;
    let width = text.text_size.expect("laid-out diff text")[0];
    runner
        .drag_xy((x + 1., y + height / 2.), (x + width - 1., y + height / 2.));
    runner.send_key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    });
    let copied = board.text().expect("Rune copied the selected code");
    assert!(
        copied.contains("receipt line 001 at revision 1"),
        "{copied:?}"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_native_surface_maintains_the_actual_diff_focus_and_scroll_across_a_layout_move()
 {
    let mut runner = start(ROOT, 1200.);
    let original = region(&runner);
    line(&runner, "Actual receipt line 001 at revision 1");
    assert!(shown(&runner, "Workspace toolbar"));
    keypress(&mut runner, Key::Tab);
    assert!(region(&runner).focused);
    keypress(&mut runner, Key::PageDown);
    assert!(region(&runner).focused);
    let after_key = line(&runner, "Actual receipt line 001 at revision 1");
    assert!(
        after_key.scrolled[1] > 50.,
        "the key must scroll the native diff"
    );

    runner.resize(390., 844.);
    let moved = region(&runner);
    assert_ne!(moved.path, original.path);
    assert_ne!(moved.rect, original.rect);
    assert_eq!(moved.key, original.key);
    assert!(moved.focused);
    let after_move = line(&runner, "Actual receipt line 001 at revision 1");
    assert!((after_move.scrolled[1] - after_key.scrolled[1]).abs() < 1.);
    keypress(&mut runner, Key::PageDown);
    assert!(
        line(&runner, "Actual receipt line 001 at revision 1").scrolled[1]
            > after_move.scrolled[1]
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    refresh(runner.state_mut(), 2);
    repaint(&mut runner);
    assert!(shown(&runner, "The selected diff is unavailable."));
    assert!(shown(&runner, "Workspace toolbar"));
    deliver(runner.state_mut(), 1, false);
    repaint(&mut runner);
    assert!(shown(&runner, "The selected diff is unavailable."));
    deliver(runner.state_mut(), 2, false);
    repaint(&mut runner);
    assert_ne!(region(&runner).key, original.key);
    assert!(!region(&runner).focused);
    assert!(shown(&runner, "Actual receipt line 001 at revision 2"));
}

#[test]
fn client_native_surface_rejects_replayed_or_duplicate_slots_and_bounds_materialized_content()
 {
    let mut first = start(ROOT, 1200.);
    let second = start(ROOT, 1200.);
    let original = region(&first);
    assert_ne!(original.key, region(&second).key);
    assert!(second.elements().iter().all(|el| el.key != original.key));
    first.state_mut().use_remote_legacy_pages();
    repaint(&mut first);
    assert!(shown(&first, "Workspace toolbar"));
    assert!(!shown(&first, "Actual receipt line 001 at revision 1"));
    assert!(first.elements().iter().all(|el| el.key != original.key));

    let new_peer = ClientScope {
        host: ReplicaId::from_bytes([80; 16]),
        pairing: "new-peer".into(),
    };
    first.state_mut().client_scope = Some(new_peer.clone());
    repaint(&mut first);
    assert!(!shown(&first, "Actual receipt line 001 at revision 1"));
    // Pairing resets the prior computer's replica before binding the new scope.
    first.state_mut().update_workspace(|workspace| {
        workspace.reset_replica();
        workspace.bind_client_graph_peer(Some(new_peer));
        ((), Vec::new())
    });
    first.state_mut().apply_host_update(
        &HostUpdate::catalog(Catalog {
            projects: vec![Project::new("work", "Work", [])],
            ..Default::default()
        }),
        0,
    );
    first.state_mut().navigate_workspace(Route::Workspace);
    refresh(first.state_mut(), 2);
    first.state_mut().update_workspace(|workspace| {
        (
            (),
            workspace.project_workspace_intent(
                "work".into(),
                ProjectWorkspaceIntent::SelectFile(Some((
                    REPO.into(),
                    PATH.into(),
                ))),
            ),
        )
    });
    deliver(first.state_mut(), 2, true);
    repaint(&mut first);
    assert!(shown(
        &first,
        "The selected diff is too large to show here."
    ));
    assert!(shown(&first, "Workspace toolbar"));
    assert!(!shown(&first, "Actual receipt line 001 at revision 1"));

    // Store the previous frame's opaque slot in Luau and attempt to replay
    // it after the native route has been detached.
    let stale_source = r#"
local ui = require("heiko").ui
local stored
return ui.root { id = "window", render = function(window, _, _, slots)
    if window.native_diff then
        stored = slots[window.native_diff.slot]
        return stored
    end
    return stored or ui.text("No slot")
end }
"#;
    let mut stale = start(stale_source, 1200.);
    let prior = region(&stale);
    stale.state_mut().navigate_workspace(Route::inbox());
    repaint(&mut stale);
    assert!(!shown(&stale, "Actual receipt line 001 at revision 1"));
    assert!(stale.elements().iter().all(|el| el.key != prior.key));
    assert!(
        stale
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("client-root-failure"))
    );

    let duplicate_source = ROOT.replace(
        "return ui.stack({ other, ui.row({ surface }) })",
        "return ui.stack({ other, surface, surface })",
    );
    let mut duplicate = start(&duplicate_source, 1200.);
    duplicate.resize(390., 844.);
    assert!(!shown(&duplicate, "Actual receipt line 001 at revision 1"));
    assert!(
        duplicate
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("client-root-failure"))
    );
}
