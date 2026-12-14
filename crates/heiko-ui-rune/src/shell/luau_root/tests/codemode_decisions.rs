use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::codemode_decisions::{
    Action,
    ModuleScope,
    PromotionStatus,
};
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;
use crate::{
    ShellAction,
    shell::luau_root::codemode_decisions::{
        CodemodeDecisions,
        finish_action,
        promotion_item_id,
        record_reply,
        submit_reviewed_promotion,
    },
};

const CODEMODE_ROOT: &str = r#"
local ui = require("heiko").ui
local cm = require("codemode-decisions")
return ui.root { id = "window", render = function(window, nav, body, children)
    local items = {}
    if window.codemode_decisions then
        local piece = cm.render(window.codemode_decisions, nav, children)
        if piece then
            table.insert(items, piece)
        end
    end
    if #items > 0 then
        return ui.stack(items)
    end
    return ui.stack({ body })
end }
"#;

// Two full 64-hex versions sharing the exact same 8-char prefix ("deadbeef")
// across two different runs so their display labels ("helper@deadbeef") match.
const VER_A1: &str =
    "deadbeef11111111111111111111111111111111111111111111111111111111";
const VER_A2: &str =
    "2222222222222222222222222222222222222222222222222222222222222222";
const VER_B1: &str =
    "deadbeef99999999999999999999999999999999999999999999999999999999";
const VER_PIN: &str =
    "3333333333333333333333333333333333333333333333333333333333333333";
const REPO_KEY: &str =
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const SOURCE_A1: &str = "return { secret_marker = 'INERT_SOURCE_A1' }";
const SOURCE_A2: &str = "return { secret_marker = 'INERT_SOURCE_A2' }";
const SOURCE_A2_REPLACED: &str =
    "return { secret_marker = 'REPLACED_CANDIDATE_SOURCE' }";
const SOURCE_B1: &str = "return { secret_marker = 'INERT_SOURCE_B1' }";
const SOURCE_PIN: &str = "return { pinned = true }";

fn install_codemode_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), CODEMODE_ROOT.into()),
                (
                    "codemode-decisions".into(),
                    include_str!(
                        "../../../../../../client/default/src/codemode-decisions.luau"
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

fn codemode_acts(events: &[WorkspaceEvent]) -> Vec<(Value, Option<String>)> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request,
                ..
            } if plugin == "heiko-codemode" => {
                Some((action.clone(), request.clone()))
            }
            _ => None,
        })
        .collect()
}

fn make_catalog() -> Catalog {
    Catalog {
        projects: vec![
            Project {
                id: ProjectId("proj-a".into()),
                name: "Project A".into(),
                repos: Vec::new(),
                plugins: BTreeMap::new(),
                hidden: false,
            },
            Project {
                id: ProjectId("proj-b".into()),
                name: "Project B".into(),
                repos: Vec::new(),
                plugins: BTreeMap::new(),
                hidden: false,
            },
        ],
        ..Catalog::default()
    }
}

fn make_run(id: &str, project: &str) -> RunView {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "model");
    run.project = ProjectId(project.into());
    run.status = RunStatus::Running;
    run
}

fn def_json(name: &str, version: &str, source: &str) -> Value {
    json!({
        "name": name,
        "version": version,
        "source": source,
        "signatures": {},
        "dependencies": {},
    })
}

fn test_json(name: &str, version: &str, passed: bool) -> Value {
    json!({
        "name": name,
        "version": version,
        "code": "return true",
        "tools": [],
        "result": {
            "name": name,
            "version": version,
            "passed": passed,
            "output": "",
            "calls": [],
            "error": null,
        },
    })
}

fn promo_request_json(
    req_id: &str,
    owner: &str,
    name: &str,
    version: &str,
    source: &str,
    digest: &str,
) -> Value {
    let root = def_json(name, version, source);
    json!({
        "op": "requested",
        "id": req_id,
        "owner": owner,
        "repository_scope": "org/app",
        "repository_key": REPO_KEY,
        "root": root,
        "versions": { version: root },
        "tests": [test_json(name, version, true)],
        "digest": digest,
    })
}

fn apply_codemode_state(
    state: &mut RuneShellState,
    run_id: &str,
    value: Value,
) {
    state.update_workspace(|ws| {
        if let Some(run) = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == run_id)
        {
            run.plugin_states
                .insert("heiko-codemode".into(), PluginValue::from_json(value));
        }
        ((), Vec::new())
    });
}

fn run_a_state(promotions: Vec<Value>) -> Value {
    json!({
        "store": { "cursor": "page-2" },
        "writes": 1,
        "modules": {
            "selected": { "helper": VER_A2 },
            "versions": {
                VER_A1: def_json("helper", VER_A1, SOURCE_A1),
                VER_A2: def_json("helper", VER_A2, SOURCE_A2),
            },
            "tests": {
                VER_A1: [test_json("helper", VER_A1, true)],
                VER_A2: [
                    test_json("helper", VER_A2, true),
                    test_json("helper", VER_A2, false),
                ],
            },
        },
        "repository_pins": {
            "run-a": {
                "owner": "run-a",
                "selected": { "base": VER_PIN },
                "versions": {
                    VER_PIN: def_json("base", VER_PIN, SOURCE_PIN),
                },
            },
        },
        "promotions": promotions,
    })
}

fn run_b_state(promotions: Vec<Value>) -> Value {
    json!({
        "store": {},
        "writes": 0,
        "modules": {
            "selected": { "helper": VER_B1 },
            "versions": {
                VER_B1: def_json("helper", VER_B1, SOURCE_B1),
            },
            "tests": {},
        },
        "repository_pins": {},
        "promotions": promotions,
    })
}

#[test]
fn client_codemode_decisions_selects_version_declines_and_approves_via_trusted_review()
 {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_codemode_root(&mut state);

    state.apply_host_update(&HostUpdate::catalog(make_catalog()), 1);
    state.apply(ShellAction::SelectProject("proj-a".into()));
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run("run-a", "proj-a"))),
        2,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run("run-b", "proj-a"))),
        3,
    );

    let promo_decline = promo_request_json(
        "req-decline",
        "run-a",
        "helper",
        VER_A1,
        SOURCE_A1,
        "digest-decline-v1",
    );
    let promo_approve = promo_request_json(
        "req-approve",
        "run-a",
        "helper",
        VER_A2,
        SOURCE_A2,
        "digest-approve-v1",
    );
    let promo_b = promo_request_json(
        "req-b",
        "run-b",
        "helper",
        VER_B1,
        SOURCE_B1,
        "digest-b-v1",
    );

    apply_codemode_state(
        &mut state,
        "run-a",
        run_a_state(vec![promo_decline, promo_approve]),
    );
    apply_codemode_state(&mut state, "run-b", run_b_state(vec![promo_b]));
    state.navigate_workspace(Route::Run(RunId("run-a".into())));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));

    let captured =
        CodemodeDecisions::capture(runner.state()).expect("codemode view");
    assert_eq!(captured.view.run_id.as_deref(), Some("run-a"));
    assert_eq!(
        captured.view.status.as_ref().map(|s| s.owner.as_str()),
        Some("heiko-codemode")
    );
    assert_eq!(captured.view.store_count, 1);

    // Provider ordering: Pin module first, then selected run module (VER_A2),
    // then previous run module (VER_A1).
    assert_eq!(captured.view.modules.len(), 3);
    assert_eq!(captured.view.modules[0].scope, ModuleScope::Pin);
    assert_eq!(captured.view.modules[0].version, VER_PIN);
    assert_eq!(captured.view.modules[1].scope, ModuleScope::Run);
    assert_eq!(captured.view.modules[1].version, VER_A2);
    assert!(captured.view.modules[1].selected);
    assert_eq!(captured.view.modules[1].passed_tests, 1);
    assert_eq!(captured.view.modules[1].total_tests, 2);
    assert_eq!(captured.view.modules[2].scope, ModuleScope::Run);
    assert_eq!(captured.view.modules[2].version, VER_A1);
    assert!(!captured.view.modules[2].selected);
    assert_eq!(captured.view.modules[2].label, "helper@deadbeef");

    // Inbox items preserve provider order across runs in proj-a and use
    // `promotion:{run}:{request_id}` item IDs.
    let inbox_ids: Vec<&str> = captured
        .view
        .inbox_items
        .iter()
        .map(|row| row.item_id.as_str())
        .collect();
    assert_eq!(
        inbox_ids,
        vec![
            promotion_item_id("run-a", "req-decline"),
            promotion_item_id("run-a", "req-approve"),
            promotion_item_id("run-b", "req-b"),
        ]
    );

    // Raw module source MUST NOT appear in untrusted View JSON.
    let view_json = serde_json::to_string(&captured.view).unwrap();
    assert!(!view_json.contains("INERT_SOURCE_A1"));
    assert!(!view_json.contains("INERT_SOURCE_A2"));
    assert!(!view_json.contains("INERT_SOURCE_B1"));

    // 1. Select VER_A1 in run-a (identical label to run-b's VER_B1) -> exact
    //    (run-a, helper, VER_A1) PluginAct emitted.
    click_control(&mut runner, "codemode-select-run-a-helper-deadbeef");
    let select_acts =
        codemode_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(select_acts.len(), 1);
    assert_eq!(
        select_acts[0].0,
        json!({
            "action": "select",
            "run": "run-a",
            "name": "helper",
            "version": VER_A1,
        })
    );

    // 2. Decline req-decline directly -> exact Promote(Declined) emitted and
    //    inspector + Inbox converge.
    click_control(&mut runner, "codemode-inspector-decline-run-a-req-decline");
    let decline_acts =
        codemode_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(decline_acts.len(), 1);
    assert_eq!(
        decline_acts[0].0,
        json!({
            "action": "promote",
            "run": "run-a",
            "request_id": "req-decline",
            "decision": "declined",
        })
    );
    runner.settle();

    let after_decline = CodemodeDecisions::capture(runner.state()).unwrap();
    assert_eq!(
        after_decline.view.promotions[0].status,
        PromotionStatus::Declined
    );
    assert!(
        !after_decline
            .view
            .inbox_items
            .iter()
            .any(|row| row.request_id == "req-decline")
    );

    // 3. Open trusted native promotion review for req-approve, then approve.
    click_control(&mut runner, "codemode-inspector-review-run-a-req-approve");
    runner.settle();
    assert!(has_key(&runner, "codemode-promotion-review-slot"));
    assert!(has_key(&runner, "codemode-promotion-approve"));
    assert!(has_text(&runner, SOURCE_A2));

    runner.click("codemode-promotion-approve").unwrap();
    let approve_acts =
        codemode_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(approve_acts.len(), 1);
    assert_eq!(
        approve_acts[0].0,
        json!({
            "action": "promote",
            "run": "run-a",
            "request_id": "req-approve",
            "decision": "approved",
        })
    );
    runner.settle();

    let after_approve = CodemodeDecisions::capture(runner.state()).unwrap();
    assert!(!after_approve.view.has_review_slot);
    assert_eq!(
        after_approve.view.promotions[1].status,
        PromotionStatus::Approved
    );
    assert!(
        !after_approve
            .view
            .inbox_items
            .iter()
            .any(|row| row.request_id == "req-approve")
    );

    // 4. Redraw / remount (viewport resize) MUST NOT emit repeated approvals.
    runner.resize(390.0, 844.0);
    runner.settle();
    runner.resize(1280.0, 860.0);
    runner.settle();
    assert!(
        codemode_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    let after_remount = CodemodeDecisions::capture(runner.state()).unwrap();
    assert_eq!(
        after_remount.view.promotions[1].status,
        PromotionStatus::Approved
    );
}

#[test]
fn client_codemode_decisions_rejects_replaced_candidate_withdrawn_grant_cross_run_late_result_and_unsupported_version()
 {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_codemode_root(&mut state);

    state.apply_host_update(&HostUpdate::catalog(make_catalog()), 1);
    state.apply(ShellAction::SelectProject("proj-a".into()));
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run("run-a", "proj-a"))),
        2,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run("run-b", "proj-a"))),
        3,
    );

    let promo_v1 = promo_request_json(
        "req-1",
        "run-a",
        "helper",
        VER_A2,
        SOURCE_A2,
        "digest-v1",
    );
    apply_codemode_state(&mut state, "run-a", run_a_state(vec![promo_v1]));
    apply_codemode_state(&mut state, "run-b", run_b_state(Vec::new()));
    state.navigate_workspace(Route::Run(RunId("run-a".into())));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    let initial = CodemodeDecisions::capture(runner.state()).unwrap();
    let v1_digest = initial.view.promotions[0].content_digest.clone();
    let v1_source_digest = initial.view.modules[2].source_digest.clone();

    // Open trusted review for v1.
    click_control(&mut runner, "codemode-inspector-review-run-a-req-1");
    runner.settle();
    assert!(has_key(&runner, "codemode-promotion-review-slot"));

    // 1. Replace candidate after opening review -> review slot closes and
    //    approving the old digest emits ZERO events.
    let promo_v2 = promo_request_json(
        "req-1",
        "run-a",
        "helper",
        VER_A2,
        SOURCE_A2_REPLACED,
        "digest-v2",
    );
    apply_codemode_state(
        runner.state_mut(),
        "run-a",
        run_a_state(vec![promo_v2]),
    );
    runner.invalidate();
    runner.settle();
    assert!(!has_key(&runner, "codemode-promotion-review-slot"));
    assert!(!submit_reviewed_promotion(
        runner.state_mut(),
        "run-a",
        "req-1",
        &v1_digest,
        true,
    ));
    assert!(
        codemode_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    let after_replace = CodemodeDecisions::capture(runner.state()).unwrap();
    assert!(
        after_replace
            .view
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("changed"))
    );

    // 2. Cross-run version selection MUST NOT bind.
    assert!(
        after_replace
            .view
            .bind(Action::SelectVersion {
                run_id: "run-b".into(),
                library: "helper".into(),
                version: VER_B1.into(),
                source_digest: v1_source_digest.clone(),
            })
            .is_none()
    );

    // 3. Fabricated direct approve action from untrusted Luau is rejected.
    assert!(
        heiko_ui_client::decode_json::<Action>(
            r#"{"kind":"approve_promotion","run_id":"run-a","request_id":"req-1","content_digest":"digest-v2"}"#,
        )
        .is_err()
    );

    // 4. Withdraw grant (switch project) -> approving v2 MUST NOT emit.
    let v2_digest = after_replace.view.promotions[0].content_digest.clone();
    runner
        .state_mut()
        .apply(ShellAction::SelectProject("proj-b".into()));
    runner.settle();
    assert!(!submit_reviewed_promotion(
        runner.state_mut(),
        "run-a",
        "req-1",
        &v2_digest,
        true,
    ));
    assert!(
        codemode_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 5. Return to proj-a, approve v2, then deliver a late result after the
    //    candidate is withdrawn -> late result is dropped cleanly and repeated
    //    approval emits ZERO extra events.
    runner
        .state_mut()
        .apply(ShellAction::SelectProject("proj-a".into()));
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-a".into())));
    runner.settle();
    assert!(submit_reviewed_promotion(
        runner.state_mut(),
        "run-a",
        "req-1",
        &v2_digest,
        true,
    ));
    let approved_acts =
        codemode_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(approved_acts.len(), 1);
    let op_id = approved_acts[0].1.clone().expect("operation id");

    // Repeated approval for same digest emits zero events.
    assert!(!submit_reviewed_promotion(
        runner.state_mut(),
        "run-a",
        "req-1",
        &v2_digest,
        true,
    ));
    assert!(
        codemode_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // Withdraw candidate then deliver late error -> dropped without surfacing
    // stale error on the withdrawn item.
    apply_codemode_state(runner.state_mut(), "run-a", run_a_state(Vec::new()));
    assert!(finish_action(
        runner.state_mut(),
        "heiko-codemode",
        &op_id,
        Some("stale host failure"),
    ));
    let after_late = CodemodeDecisions::capture(runner.state()).unwrap();
    assert!(after_late.view.last_error.is_none());

    // 6. Unsupported version surfaces host rejection without emitting PluginAct.
    let bad_state = json!({
        "store": {},
        "writes": 0,
        "modules": {
            "selected": { "helper": VER_A2 },
            "versions": {
                VER_A2: def_json("helper", VER_A2, SOURCE_A2),
                "unsupported-ver": def_json("helper", "unsupported-ver", SOURCE_A1),
            },
            "tests": {},
        },
        "repository_pins": {},
        "promotions": [],
    });
    apply_codemode_state(runner.state_mut(), "run-a", bad_state);
    runner.invalidate();
    runner.settle();
    let bad_capture = CodemodeDecisions::capture(runner.state()).unwrap();
    let bad_row = bad_capture
        .view
        .modules
        .iter()
        .find(|row| row.version == "unsupported-ver")
        .expect("unsupported version row");
    let bad_binding = bad_capture
        .view
        .bind(Action::SelectVersion {
            run_id: "run-a".into(),
            library: "helper".into(),
            version: "unsupported-ver".into(),
            source_digest: bad_row.source_digest.clone(),
        })
        .expect("binds for host validation");
    bad_capture.apply(runner.state_mut(), &bad_binding);
    assert!(
        codemode_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    let after_bad = CodemodeDecisions::capture(runner.state()).unwrap();
    assert!(
        after_bad
            .view
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("unsupported"))
    );

    // Host ActionReply error also surfaces in View::last_error.
    assert!(record_reply(
        runner.state_mut(),
        "heiko-codemode",
        &json!({ "error": "Promotion: host rejected unsupported version" }),
    ));
    let after_reply = CodemodeDecisions::capture(runner.state()).unwrap();
    assert_eq!(
        after_reply.view.last_error.as_deref(),
        Some("Promotion: host rejected unsupported version")
    );
}
