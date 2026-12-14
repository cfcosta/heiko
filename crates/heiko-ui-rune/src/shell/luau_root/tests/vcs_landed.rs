use heiko_agent::tool::RunId;
use heiko_ui_client::vcs_landed::{OWNER, landed_file_key};
use heiko_ui_plugin::{PluginValue, tree::Node};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView, ToolCard, ToolState},
    workspace::WorkspaceEvent,
};
use serde_json::json;

use super::*;
use crate::shell::luau_root::vcs_landed::landed_diff_fetch_key;

const VCS_LANDED_ROOT: &str = r#"
local ui = require("heiko").ui
local vcs_landed = require("vcs-landed")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.vcs_landed then
        local surface = vcs_landed.render(window.vcs_landed, window, nav, children)
        if window.viewport.width < 720 then
            return ui.stack({ surface })
        end
        return ui.split(ui.text("Run rail"), surface, 240)
    end
    return ui.stack({ body })
end }
"#;

fn install_vcs_landed_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), VCS_LANDED_ROOT.into()),
                (
                    "vcs-landed".into(),
                    include_str!(
                        "../../../../../../client/default/src/vcs-landed.luau"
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

fn run_with_tool_card_and_landings(
    run_id: &str,
    landed_payload: serde_json::Value,
) -> RunView {
    let mut run = RunView::new(
        RunId(run_id.into()),
        "Multi-repo landing",
        "coder",
        "gpt-6-luna",
    );
    run.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    // Interactive tool card touching the exact same path `src/lib.rs`.
    let mut tool_card =
        ToolCard::new("call-1", "vcs_diff", json!({ "path": "src/lib.rs" }));
    tool_card.state = ToolState::Done {
        summary: Some("1 file".into()),
    };
    run.items.push(Item::Tool(Box::new(tool_card)));
    run.plugin_states
        .insert(OWNER.to_owned(), PluginValue::from_json(landed_payload));
    run
}

fn two_repo_landings_payload() -> serde_json::Value {
    json!({
        "landed": [
            {
                "repo_id": "api",
                "repo_name": "API",
                "landing_id": "land-api-1",
                "landing_revision": "rev-api-111",
                "state": "ready",
                "change_count": 2,
                "file_count": 1,
                "changes": [
                    {
                        "change_id": "kmpqrstuvwxyz111",
                        "first_line": "API retry budget",
                        "is_tip": true,
                        "bookmarks": ["main"]
                    },
                    {
                        "change_id": "kmpqrstuvwxyz110",
                        "first_line": "API base types",
                        "is_tip": false
                    }
                ],
                "files": [
                    {
                        "path": "src/lib.rs",
                        "kind": "modified",
                        "added": 4,
                        "removed": 1
                    }
                ]
            },
            {
                "repo_id": "web",
                "repo_name": "Web",
                "landing_id": "land-web-1",
                "landing_revision": "rev-web-222",
                "state": "ready",
                "change_count": 1,
                "file_count": 1,
                "changes": [
                    {
                        "change_id": "zxywvutsrqpon222",
                        "first_line": "Web header layout",
                        "is_tip": true
                    }
                ],
                "files": [
                    {
                        "path": "src/lib.rs",
                        "kind": "added",
                        "added": 7,
                        "removed": 0
                    }
                ]
            },
            {
                "repo_id": "docs",
                "repo_name": "Docs",
                "landing_id": "land-empty",
                "landing_revision": "rev-docs-000",
                "state": "empty",
                "change_count": 0,
                "file_count": 0
            },
            {
                "repo_id": "ops",
                "repo_name": "Ops",
                "landing_id": "land-unavail",
                "landing_revision": "rev-ops-999",
                "state": "unavailable",
                "unavailable_reason": "Landing snapshot was garbage-collected.",
                "change_count": 0,
                "file_count": 0
            }
        ]
    })
}

fn setup_runner(
    width: f32,
    run: RunView,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let run_id = run.id.clone();
    let mut state = workspace(width);
    install_vcs_landed_root(&mut state);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 0);
    state.navigate_workspace(Route::Run(run_id));
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::new(state, (width, 844.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("vcs_landed root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

fn control_handle(live: &Mutex<Live>, key: &str) -> Handle {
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

fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let el = runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some(label)
        })
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let key = el.key.expect("button key");
    runner.click(&key).unwrap();
}

fn has_text_containing(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|t| t.contains(needle)))
    })
}

fn deliver_landed_diff(
    runner: &mut RuneScreenRunner,
    repo_id: &str,
    landing_id: &str,
    landing_revision: &str,
    path: &str,
    unified: &str,
) {
    let key =
        landed_diff_fetch_key(repo_id, landing_id, landing_revision, path);
    let node = Node::Diff {
        text: unified.to_owned(),
        path: Some(path.to_owned()),
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::PluginFetched {
            plugin: OWNER.to_owned(),
            key,
            reply: serde_json::to_value(&node).unwrap(),
        },
        0,
    );
    runner.invalidate();
    runner.settle();
}

#[test]
fn client_vcs_landed_multi_repo_same_path_isolation_and_native_diff() {
    let run = run_with_tool_card_and_landings(
        "run-landed-1",
        two_repo_landings_payload(),
    );
    let (mut runner, live) = setup_runner(1200.0, run);

    // Pre-populate interactive tool-card expansion state for the exact same path.
    runner
        .state_mut()
        .expanded_cards
        .insert(("run-landed-1".into(), "call-1".into()));
    runner
        .state_mut()
        .local_plugin_ui
        .entry(OWNER)
        .or_default()
        .insert(
            "open:file:run-landed-1:call-1:src/lib.rs".into(),
            json!(true),
        );

    // Active owner is heiko-default-root/window, zero legacy fallback, zero events on render.
    assert!(runner.state_mut().take_workspace_events().is_empty());
    let ActiveRoot::Installed { id, .. } = &runner.state().window_root else {
        panic!("expected installed Luau root");
    };
    assert_eq!(id.package.as_str(), "heiko-default-root");
    assert_eq!(id.contribution.as_str(), "window");
    {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        assert!(!super::frame_has_key(
            rendered.frame.plan.root(),
            "legacy-root-body"
        ));
    }

    // Authoritative revision and counts for api landing are rendered.
    assert!(has_text_containing(
        &runner,
        "API · rev rev-api-111 · 2 changes · 1 file"
    ));

    // Expand api/src/lib.rs -> emits exactly one read-only PluginFetch pinned to api/land-api-1/rev-api-111.
    click_label(&mut runner, "Landed file api/src/lib.rs");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events,
        vec![WorkspaceEvent::PluginFetch {
            plugin: OWNER.to_owned(),
            key: landed_diff_fetch_key(
                "api",
                "land-api-1",
                "rev-api-111",
                "src/lib.rs",
            ),
            action: json!({
                "act": "landed_diff",
                "repo_id": "api",
                "landing_id": "land-api-1",
                "landing_revision": "rev-api-111",
                "path": "src/lib.rs",
            }),
        }]
    );

    // Deliver api unified diff and verify native diff region at desktop and phone widths.
    deliver_landed_diff(
        &mut runner,
        "api",
        "land-api-1",
        "rev-api-111",
        "src/lib.rs",
        "@@ -1,1 +1,2 @@\n-old api line\n+new api landed line\n",
    );
    assert!(has_text_containing(&runner, "new api landed line"));
    assert!(runner.elements().iter().any(|el| {
        !el.exiting
            && el.role == "region"
            && el.label.as_deref() == Some("Landed diff for api/src/lib.rs")
    }));

    runner.resize(390.0, 844.0);
    assert!(has_text_containing(&runner, "new api landed line"));
    assert!(runner.elements().iter().any(|el| {
        !el.exiting
            && el.role == "region"
            && el.label.as_deref() == Some("Landed diff for api/src/lib.rs")
    }));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Switch to web landing: zero events, api hunks disappear, web src/lib.rs is NOT expanded.
    click_label(&mut runner, "Landing web land-web-1");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(has_text_containing(
        &runner,
        "Web · rev rev-web-222 · 1 change · 1 file"
    ));
    assert!(!has_text_containing(&runner, "new api landed line"));

    // Expand web/src/lib.rs and verify web hunks appear independently.
    click_label(&mut runner, "Landed file web/src/lib.rs");
    let web_events = runner.state_mut().take_workspace_events();
    assert_eq!(web_events.len(), 1);
    deliver_landed_diff(
        &mut runner,
        "web",
        "land-web-1",
        "rev-web-222",
        "src/lib.rs",
        "@@ -0,0 +1,1 @@\n+new web landed line\n",
    );
    assert!(has_text_containing(&runner, "new web landed line"));
    assert!(!has_text_containing(&runner, "new api landed line"));

    // Interactive tool-card expansion state remained completely untouched.
    assert!(
        runner
            .state()
            .expanded_cards
            .contains(&("run-landed-1".into(), "call-1".into()))
    );
    assert_eq!(
        runner
            .state()
            .local_plugin_ui
            .get(OWNER)
            .and_then(|m| m.get("open:file:run-landed-1:call-1:src/lib.rs")),
        Some(&json!(true))
    );
}

#[test]
fn client_vcs_landed_drops_late_response_and_distinguishes_unavailable_from_empty()
 {
    let run = run_with_tool_card_and_landings(
        "run-landed-2",
        two_repo_landings_payload(),
    );
    let (mut runner, live) = setup_runner(1200.0, run);

    // Expand api/src/lib.rs (fetch in flight), capture its handle, then switch to web BEFORE api replies.
    click_label(&mut runner, "Landed file api/src/lib.rs");
    assert_eq!(runner.state_mut().take_workspace_events().len(), 1);
    let stale_api_file_key = format!(
        "vcs-landed-file-{}",
        landed_file_key("api", "run-landed-2", "land-api-1", "src/lib.rs")
    );
    let stale_api_handle = control_handle(&live, &stale_api_file_key);

    click_label(&mut runner, "Landing web land-web-1");
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Deliver late response for api/land-api-1 while web/land-web-1 is selected:
    // zero stale hunks, no duplicate entry, no host mutation.
    deliver_landed_diff(
        &mut runner,
        "api",
        "land-api-1",
        "rev-api-111",
        "src/lib.rs",
        "@@ -1,1 +1,1 @@\n+stale api late hunk\n",
    );
    assert!(!has_text_containing(&runner, "stale api late hunk"));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Pressing the captured stale handle from api emits zero events.
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_api_handle);
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Empty landing renders verified empty state.
    click_label(&mut runner, "Landing docs land-empty");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(has_text_containing(
        &runner,
        "Verified empty landing (0 changes)."
    ));
    assert!(!has_text_containing(
        &runner,
        "Landing snapshot was garbage-collected."
    ));

    // Unavailable landing renders distinct unavailable copy, never conflated with verified empty.
    click_label(&mut runner, "Landing ops land-unavail");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(has_text_containing(
        &runner,
        "Landing snapshot was garbage-collected."
    ));
    assert!(!has_text_containing(
        &runner,
        "Verified empty landing (0 changes)."
    ));
}
