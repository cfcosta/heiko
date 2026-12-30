use std::collections::BTreeMap;

use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{HostCommand, catalog::SlotInfo, models::ModelChoice};
use serde_json::json;

use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

const SECRET_CANARY: &str = "ts-synthetic-canary-406-never-leak";

fn management_catalog(digest: &str) -> Catalog {
    let mut catalog = Catalog {
        owners: Some(OwnerCatalog::new([(
            heiko_ui_plugin::OwnerId::Personal,
            "Work layout",
        )])),
        slots: vec![SlotInfo {
            name: "heiko.provider".into(),
            candidates: vec!["provider-one".into(), "provider-two".into()],
        }],
        ..Catalog::default()
    };
    catalog.models.settings.composer = ModelChoice::new(
        "model-to-keep",
        heiko_ui_state::models::Effort::default(),
    );
    catalog.plugin_data.insert(
        "heiko-decide".into(),
        PluginValue::from_json(json!({ "status": "unconfigured" })),
    );
    catalog.plugin_data.insert(
        "heiko-mcp".into(),
        PluginValue::from_json(json!({
            "servers": [
                {
                    "name": "files",
                    "defined": "settings",
                    "enabled": true,
                    "state": "connected",
                }
            ]
        })),
    );
    catalog.plugin_data.insert(
        "heiko-luau-plugins".into(),
        PluginValue::from_json(json!({
            "plugins": [
                {
                    "name": "failing-plugin",
                    "version": digest, "description": "",
                    "tests": [],
                    "state":{"kind":"failing", "source":"user"}
                },
                {
                    "name": "alpha",
                    "version": digest, "description": "",
                    "tests": [],
                    "state":{"kind":"active", "declaration":{"name":"alpha"},"origin":{"source":"user"}}
                }
            ]
        })),
    );
    catalog
}

fn seeded_management_state(
    width: f32,
    height: f32,
    phone: bool,
    digest: &str,
) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.set_phone_preview(phone);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(management_catalog(digest))),
        0,
    );
    state.select_owner(heiko_ui_plugin::OwnerId::Personal);
    state.take_workspace_events();
    state
}

fn assert_secret_canary_absent(runner: &RuneScreenRunner, canary: &str) {
    assert_canary_absent(runner, canary);
    assert!(
        runner.state().synced_plugin_inputs.is_empty(),
        "trusted secret input must never enter synced_plugin_inputs"
    );
}

#[test]
fn client_management_ownership_rejects_stale_scope_and_preserves_trusted_secret_boundary()
 {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    // 1. Stale action handle captured before a scope/digest refresh is
    //    rejected with zero side effects.
    let mut state = seeded_management_state(1280.0, 800.0, false, "scope-a");
    state.navigate_workspace(Route::Plugins);
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed.clone()),
    )
    .expect("mount Plugins under heiko-default-root");
    runner.settle();

    let live = live_root(&runner);
    let stale_handle = {
        let live = live.lock().unwrap();
        let rendered = live.rendered.as_ref().unwrap();
        assert_eq!(rendered.owner.package.as_str(), "heiko-default-root");
        let control = rendered
            .frame
            .base_controls
            .iter()
            .find(|control| {
                matches!(
                    &rendered.frame.targets[*control],
                    Effect::Dispatch(value)
                        if value.get("kind").and_then(serde_json::Value::as_str)
                            == Some("plugin_directory_set_enabled")
                            && value
                                .get("enabled")
                                .and_then(serde_json::Value::as_bool)
                                == Some(false)
                )
            })
            .expect("SetEnabled(false) control on waiting-plugin");
        live.registry
            .handle(rendered.mount, control)
            .expect("handle for stale control")
    };

    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(management_catalog("scope-b"))),
        0,
    );
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();

    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_handle,
        Source::Pointer,
    );
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale scope handle must not emit WorkspaceEvent"
    );

    // 2. Trusted secret entry on heiko-decide/key keeps secret material out
    //    of Luau props/elements/synced_plugin_inputs and cancels cleanly
    //    across scope changes without emitting PluginAct.
    let mut key_state =
        seeded_management_state(1280.0, 800.0, false, "scope-key");
    key_state.navigate_workspace(Route::Plugin {
        plugin: "heiko-decide".into(),
        page: "key".into(),
        params: BTreeMap::new(),
    });
    key_state.take_workspace_events();
    let mut key_runner = RuneScreenRunner::with_root(
        key_state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount heiko-decide/key under heiko-default-root");
    key_runner.settle();

    click(&mut key_runner, "Add TypeSafe key");
    key_runner
        .click("decide-key-input")
        .expect("trusted decide-key-input slot must be mounted");
    key_runner.send_key(rune::KeyEvent {
        key: rune::Key::Text(SECRET_CANARY.into()),
        mods: rune::Mods::default(),
    });
    assert_secret_canary_absent(&key_runner, SECRET_CANARY);

    // Scope change before confirm cancels key entry without emitting PluginAct.
    key_runner.state_mut().navigate_workspace(Route::Plugins);
    key_runner.invalidate();
    key_runner.settle();
    let events = key_runner.state_mut().take_workspace_events();
    assert!(
        !events.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Command(HostCommand::PluginAct { plugin, .. }) if plugin == "heiko-decide"
        )),
        "scope change before confirm must not emit heiko-decide PluginAct: {events:?}"
    );
    assert_secret_canary_absent(&key_runner, SECRET_CANARY);
}

pub(super) fn agents() -> heiko_ui_plugin::Registry {
    heiko_ui_plugin::Registry::new().with(heiko_agents::AgentsUi)
}

pub(super) fn agent_page(state: &RuneShellState) -> serde_json::Value {
    agents()
        .client_surfaces()
        .find(|surface| surface.key() == "agents")
        .unwrap()
        .capture(state)
        .unwrap()
        .view
}

fn dispatch(state: &mut RuneShellState, value: serde_json::Value) {
    let kind = value["kind"].as_str().unwrap();
    agents().dispatch_client_surface(kind, &value, state);
}

#[test]
fn agent_delivery_rechecks_owner_and_control_after_a_catalog_change() {
    let mut state = workspace(1000.);
    let agent = "0199b283-f06a-722b-8c75-476700ee1002";
    let mut catalog = state.with_workspace(|ws| ws.synced.catalog.clone());
    catalog.plugin_data.insert(
        "heiko-agents".into(),
        PluginValue::from_json(json!({ "agents": [{
            "id": agent, "name": "beta", "purpose": "review",
            "status": {"state":"broken", "paused":true, "error":"meter offline"},
            "triggers": [], "used_today":0, "daily_cap":10,"grant":{"since":0,"tokens":0}, "queued":0
        }]})),
    );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();
    let mut send = |agent: &str, delivery: &str| {
        dispatch(
            &mut state,
            json!({
                "kind":"agent_panel_delivery", "agent":agent, "delivery":delivery
            }),
        );
        state.take_workspace_events()
    };
    assert!(send(agent, "pause").is_empty());
    assert!(send("0199b283-f06a-722b-8c75-476700ee1003", "resume").is_empty());
    assert!(send(agent, "allow_more").is_empty());
    assert!(matches!(send(agent, "resume").as_slice(),
        [WorkspaceEvent::Command(HostCommand::PluginAct { plugin, action, .. })]
            if plugin == "heiko-agents" && action == &json!({"act":"for","agent":agent,"operation":{"delivery":"resume"}})
    ));
}

#[test]
fn timer_confirmation_belongs_to_one_visible_schedule_revision() {
    use heiko_ui_plugin::agents::{AgentId, NAME, ScheduleId};

    let mut state = workspace(1000.);
    let agent: AgentId =
        "0199b283-f06a-722b-8c75-476700ee1002".parse().unwrap();
    let ids = [(); 5].map(|_| ScheduleId::allocate());
    let catalog = |next| {
        let scheduled: Vec<_> = ids.iter().enumerate().map(|(i, id)| json!({
            "id":id, "name":format!("timer-{i}"), "note":"Check my pull request",
            "when":{"kind":"once"}, "action":"wake", "next":next
        })).collect();
        let mut catalog = state.with_workspace(|ws| ws.synced.catalog.clone());
        catalog.plugin_data.insert(NAME.into(), json!({"agents":[{
            "id":agent, "name":"beta", "purpose":"review", "status":{"state":"waiting"},
            "triggers":[], "used_today":0, "grant":{"since":0,"tokens":0}, "queued":0,
            "scheduled":scheduled
        }]}).into());
        HostUpdate::catalog(catalog)
    };
    let (first, revised) = (catalog(100), catalog(200));
    state.apply_host_update(&first, 0);
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();
    let click = |index: usize, action: &str| {
        json!({
            "kind":"agent_timer", "target":{"agent":agent,"schedule":ids[index]}, "action":action
        })
    };

    assert_eq!(
        agent_page(&state)["wakes"]["scheduled"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    dispatch(&mut state, click(4, "request"));
    dispatch(&mut state, click(4, "confirm"));
    dispatch(&mut state, click(0, "confirm"));
    dispatch(&mut state, click(0, "request"));
    dispatch(&mut state, click(1, "confirm"));
    assert_eq!(
        agent_page(&state)["wakes"]["scheduled"][0]["status"],
        "confirming"
    );
    assert!(state.take_workspace_events().is_empty());

    state.apply_host_update(&revised, 1);
    state.take_workspace_events();
    dispatch(&mut state, click(0, "confirm"));
    assert!(state.take_workspace_events().is_empty());
    dispatch(&mut state, click(0, "request"));
    dispatch(&mut state, click(0, "confirm"));
    dispatch(&mut state, click(0, "request"));
    dispatch(&mut state, click(0, "confirm"));
    assert!(matches!(state.take_workspace_events().as_slice(),
        [WorkspaceEvent::Command(HostCommand::PluginAct { action, request:Some(_), .. })]
            if action == &json!({"act":"for", "agent":agent, "operation":{"unschedule":ids[0]}})
    ));
}

#[test]
fn a_new_agent_can_first_arrive_in_a_phone_snapshot() {
    use heiko_ui_plugin::{
        OwnerId,
        agents::AgentId,
        client_surface::ClientActionHost,
    };

    let mut state = workspace(390.);
    let owner = AgentId::allocate().scope();
    state.navigate_owner(owner);
    assert_eq!(state.active_owner(), OwnerId::Personal);
    let mut snapshot = state.with_workspace(|ws| ws.synced.clone());
    snapshot.catalog.owners = Some(OwnerCatalog::new([
        (OwnerId::Personal, "Personal"),
        (owner, "New teammate"),
    ]));
    state.apply_host_update(&HostUpdate::Snapshot(Box::new(snapshot)), 1);
    assert_eq!(state.active_owner(), owner);
    assert!(state.pending_owner.is_none());
}

#[test]
fn phone_snapshot_keeps_submissions_pending_until_their_own_result() {
    use heiko_ui_plugin::agents::{AgentId, NAME, NoticeId};

    let mut state = workspace(390.);
    state.bind_client(Some(heiko_ui_state::pairing::ClientScope {
        host: heiko_crdt::dot::ReplicaId::from_bytes([7; 16]),
        pairing: "phone".into(),
    }));
    let agent: AgentId =
        "0199b283-f06a-722b-8c75-476700ee1002".parse().unwrap();
    let repository = NoticeId::allocate();
    let question = NoticeId::allocate();
    let mut snapshot = state.with_workspace(|ws| ws.synced.clone());
    snapshot.catalog.plugin_data.insert(NAME.into(), json!({"agents":[{
        "id":agent,"name":"beta","purpose":"review","status":{"state":"waiting"},
        "triggers":[],"used_today":0,"grant":{"since":0,"tokens":0},"queued":0,
        "notices":[
            {"id":repository,"at":1,"kind":"repository","text":"Make local changes?",
             "request":{"repo":"acme/api","listing":{"kind":"unlisted"},"via":null}},
            {"id":question,"at":2,"kind":"free_text","text":"What should I fix?"}
        ]
    }]}).into());
    let catalog = HostUpdate::catalog(snapshot.catalog.clone());
    state.apply_host_update(&catalog, 1);
    let notice = |id, reply| json!({"kind":"agent_notice","target":{"agent":agent, "notice_id":id},"reply":reply});
    let allow = notice(repository, json!({"repository":"allow"}));
    let submit = notice(question, json!("submit"));
    let text = format!("agent-answer/{agent}/{question}");
    let plugins = agents();
    let management = plugins
        .client_surfaces()
        .find(|surface| surface.key() == "agents")
        .unwrap();
    assert!(management.permits_edit(&state, &text));
    assert!(
        !management.permits_edit(
            &state,
            &format!("agent-answer/{agent}/{repository}")
        )
    );
    assert!(!management.permits_edit(&state, &format!("{text}/extra")));
    state.plugin_inputs.entry(text.clone()).or_default().text = "Login".into();
    dispatch(&mut state, submit.clone());
    assert!(!management.permits_edit(&state, &text));
    dispatch(&mut state, allow.clone());
    let delivery = |state: &RuneShellState, id: NoticeId| {
        let page = agent_page(state);
        page["notices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["notice_id"] == json!(id))
            .unwrap()["delivery"]["state"]
            .clone()
    };
    assert_eq!(delivery(&state, question), "pending");
    assert_eq!(delivery(&state, repository), "pending");

    state.apply_host_update(&catalog, 2);
    let request = state
        .take_workspace_events()
        .into_iter()
        .find_map(|event| match event {
            WorkspaceEvent::Command(HostCommand::PluginAct {
                action,
                request,
                ..
            }) if action["operation"].get("repository").is_some() => request,
            _ => None,
        })
        .unwrap();
    dispatch(&mut state, allow.clone());
    assert!(state.take_workspace_events().is_empty());

    state.apply_host_update(&HostUpdate::Snapshot(Box::new(snapshot)), 3);
    assert!(!management.permits_edit(&state, &text));
    state.take_workspace_events();
    dispatch(&mut state, allow.clone());
    assert!(state.take_workspace_events().is_empty());
    use heiko_ui_plugin::client_surface::{
        ActionResult,
        submission::Resolution,
    };
    agents().notify_plugin_action_finished(
        &ActionResult {
            plugin: NAME,
            request,
            outcome: Resolution::Unconfirmed,
        },
        &mut state,
    );
    dispatch(&mut state, submit);
    assert!(state.take_workspace_events().is_empty());
    assert_eq!(delivery(&state, question), "pending");
    assert_eq!(delivery(&state, repository), "failed");
    assert_eq!(state.plugin_inputs[&text].text, "Login");
    dispatch(&mut state, allow);
    assert!(matches!(state.take_workspace_events().as_slice(),
        [WorkspaceEvent::Command(HostCommand::PluginAct { action, request:Some(next), .. })]
            if *next != request && action == &json!({"act":"for","agent":agent,"operation":{"repository":{"notice":repository,"decision":"allow"}}})
    ));
}

#[test]
fn phone_revoke_is_bound_to_the_exact_pairing_shown_on_screen() {
    use heiko_ui_plugin::phones::{NAME, PAGE};

    let catalog = |stamp: &str| {
        let mut catalog = management_catalog("phones");
        catalog.plugin_data.insert(NAME.into(), PluginValue::from_json(json!({
            "state":"listening", "addresses": [{"ip":"::1","label":"Loopback"}],
            "code":{"text":"test","address":"[::1]:7443","secret":"test","certificate":"test","lines":[],"expires":0}, "paired": [
                {"id":"phone", "name":"Office", "paired_at": stamp}
            ]
        })));
        HostUpdate::catalog(catalog)
    };
    let mut state = seeded_management_state(1280., 800., false, "phones");
    state.apply_host_update(&catalog("2026-09-30T12:03:11Z"), 1);
    state.navigate_workspace(Route::plugin_page(NAME, PAGE));
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);
    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280., 800.),
        &roots,
        &Choice::Installed(installed),
    )
    .unwrap();
    runner.settle();
    let live = live_root(&runner);
    let button = || {
        let live = live.lock().unwrap();
        let mut choices = live
            .rendered
            .as_ref()
            .unwrap()
            .frame
            .targets
            .values()
            .filter_map(|effect| match effect {
                Effect::Dispatch(payload)
                    if payload["kind"] == "phones_choose" =>
                {
                    Some(payload.clone())
                }
                _ => None,
            });
        let revoke = choices.next().expect("rendered revoke button");
        assert!(
            choices.next().is_none(),
            "the active IPv6 listener must not be selectable"
        );
        revoke
    };
    let old = button();
    runner
        .state_mut()
        .apply_host_update(&catalog("2026-09-30T12:03:47Z"), 2);
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();
    ui_dispatch::apply(runner.state_mut(), old);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "the old button cannot revoke a replacement even within the same minute"
    );
    ui_dispatch::apply(runner.state_mut(), button());
    let sent = runner.state_mut().take_workspace_events();
    assert!(
        matches!(sent.as_slice(), [WorkspaceEvent::Command(HostCommand::PluginAct {plugin,action,..})] if plugin==NAME && action["act"]=="revoke" && action["id"]=="phone"),
        "{sent:?}"
    );
}

#[test]
fn team_chat_enter_submits_and_shift_enter_inserts_newline() {
    use heiko_ui_plugin::agents::{AgentId, NAME};
    use rune::{Key, KeyEvent, Mods};

    heiko_ui_state::plugins::install_if_unset(agents);
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let agent: AgentId =
        "0199b283-f06a-722b-8c75-476700ee1099".parse().unwrap();
    let owner = agent.scope();
    let mut state = workspace(1280.0);
    state.window_size = (1280.0, 800.0);
    let mut catalog = Catalog {
        owners: Some(OwnerCatalog::new([
            (heiko_ui_plugin::OwnerId::Personal, "Personal"),
            (owner, "Milo"),
        ])),
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        NAME.into(),
        json!({
            "agents": [{
                "id": agent,
                "name": "Milo",
                "purpose": "Help coordinate tasks",
                "status": { "state": "waiting" },
                "triggers": [],
                "used_today": 0,
                "grant": { "since": 0, "tokens": 0 },
                "queued": 1,
                "notices": []
            }]
        })
        .into(),
    );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    state.select_owner(owner);
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount team chat under heiko-default-root");
    runner.settle();

    runner
        .click("team-message")
        .expect("focus team-message input");
    runner.settle();
    for ch in "First line".chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    for ch in "Second line".chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.settle();
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "Shift+Enter must insert a newline without submitting"
    );

    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runner.settle();

    let sent = runner.state_mut().take_workspace_events();
    assert!(
        matches!(
            sent.as_slice(),
            [WorkspaceEvent::Command(HostCommand::PluginAct {
                plugin,
                action,
                ..
            })] if plugin == NAME
                && action
                    == &json!({
                        "act": "for",
                        "agent": agent,
                        "operation": { "say": "First line\nSecond line" }
                    })
        ),
        "Enter on team-message must submit AgentAction::Say; got {sent:?}"
    );
}

#[test]
fn agent_free_text_notice_enter_submits_answer() {
    use heiko_ui_plugin::agents::{AgentId, NAME, NoticeId};
    use rune::{Key, KeyEvent, Mods};

    heiko_ui_state::plugins::install_if_unset(agents);
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let agent: AgentId =
        "0199b283-f06a-722b-8c75-476700ee1098".parse().unwrap();
    let owner = agent.scope();
    let question = NoticeId::allocate();
    let mut state = workspace(1280.0);
    state.window_size = (1280.0, 800.0);
    let mut catalog = Catalog {
        owners: Some(OwnerCatalog::new([
            (heiko_ui_plugin::OwnerId::Personal, "Personal"),
            (owner, "Milo"),
        ])),
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        NAME.into(),
        json!({
            "agents": [{
                "id": agent,
                "name": "Milo",
                "purpose": "Help coordinate tasks",
                "status": { "state": "waiting" },
                "triggers": [],
                "used_today": 0,
                "grant": { "since": 0, "tokens": 0 },
                "queued": 0,
                "notices": [{
                    "id": question,
                    "at": 1,
                    "kind": "free_text",
                    "text": "What should I prioritize?"
                }]
            }]
        })
        .into(),
    );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    state.select_owner(owner);
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount agent notice under heiko-default-root");
    runner.settle();

    let dom_key = format!("agent-answer/{agent}/{question}");
    runner.click(&dom_key).expect("focus notice answer input");
    runner.settle();
    for ch in "Ship it".chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runner.settle();

    let sent = runner.state_mut().take_workspace_events();
    assert!(
        matches!(
            sent.as_slice(),
            [WorkspaceEvent::Command(HostCommand::PluginAct {
                plugin,
                action,
                ..
            })] if plugin == NAME
                && action
                    == &json!({
                        "act": "for",
                        "agent": agent,
                        "operation": {
                            "answer": {
                                "notice": question,
                                "answer": "Ship it"
                            }
                        }
                    })
        ),
        "Enter on free-text notice input must submit the answer; got {sent:?}"
    );
}
