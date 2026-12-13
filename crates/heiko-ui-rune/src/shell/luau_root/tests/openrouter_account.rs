use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::openrouter_account::{Action, Placement, SignInPhase};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{pairing::ClientScope, setup::SetupStep};
use serde_json::{Value, json};

use super::*;
use crate::shell::luau_root::openrouter_account;

const TOKEN_CANARY: &str = "sk-or-v1-secret-canary-99182";
const CALLBACK_CANARY: &str =
    "http://127.0.0.1:8788/oauth2callback?code=secret-code-44210";
const AUTH_URL_CANARY: &str = "https://openrouter.ai/auth?callback_url=http://127.0.0.1:8788/oauth2callback&code_challenge=secret-pkce-77312";

const ROOT: &str = r#"
local ui = require("heiko").ui
local openrouter = require("openrouter-account")
return ui.root { id = "window", render = function(window, nav, body, slots)
	if not window.openrouter_account then
		return body
	end
	return openrouter.render(window.openrouter_account, nav, slots)
end }
"#;

fn fixture_root() -> Root {
    Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("openrouter-fixture"),
            [
                ("client".into(), ROOT.into()),
                (
                    "openrouter-account".into(),
                    include_str!(
                        "../../../../../../client/default/src/openrouter-account.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap()
}

fn publish_openrouter(state: &mut RuneShellState, data: Value) {
    let mut catalog =
        state.with_workspace(|workspace| workspace.synced.catalog.clone());
    catalog.plugin_data.insert(
        openrouter_account::PLUGIN.into(),
        PluginValue::from_json(data),
    );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
}

fn openrouter_setup_route() -> Route {
    Route::Setup(SetupStep::Plugin {
        plugin: openrouter_account::PLUGIN,
        step: openrouter_account::STEP,
    })
}

fn chatgpt_setup_route() -> Route {
    Route::Setup(SetupStep::Plugin {
        plugin: "heiko-chatgpt",
        step: "sign-in",
    })
}

fn take_openrouter_acts(state: &mut RuneShellState) -> Vec<Value> {
    state
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == openrouter_account::PLUGIN =>
            {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn client_openrouter_account_replays_setup_and_models_lifecycle_and_same_label_switch()
 {
    for (width, height) in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut state = workspace(width);
        publish_openrouter(
            &mut state,
            json!({
                "sign_in": { "state": "none" },
                "accounts": []
            }),
        );
        state.navigate_workspace(openrouter_setup_route());
        state.install_local_root(fixture_root()).unwrap();

        let mut runner = RuneScreenRunner::new(state, (width, height));
        {
            let ActiveRoot::Installed {
                client: Some(live), ..
            } = &runner.state().window_root
            else {
                panic!("expected installed Luau root");
            };
            let live = live.lock().unwrap();
            let rendered = live.rendered.as_ref().unwrap();
            assert_eq!(rendered.owner.package.as_str(), "openrouter-fixture");
            assert_eq!(rendered.owner.contribution.as_str(), "window");
        }

        // 1. Setup placement: start sign-in, cancel, retry, synthetic callback.
        let mut tracker = openrouter_account::Tracker::default();
        let idle = openrouter_account::Index::capture(runner.state(), &tracker)
            .expect("computer-local setup view");
        assert_eq!(idle.view.placement, Placement::Setup);
        assert_eq!(idle.view.phase, SignInPhase::Idle);
        assert!(idle.view.can_sign_in);
        assert!(!idle.view.can_cancel);

        let sign_in = idle.view.bind(Action::SignIn {}).unwrap();
        idle.apply(runner.state_mut(), &mut tracker, &sign_in);
        assert_eq!(
            take_openrouter_acts(runner.state_mut()),
            vec![json!({ "do": "sign_in" })]
        );
        let first_attempt = tracker.attempt();

        publish_openrouter(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "waiting", "url": AUTH_URL_CANARY },
                "accounts": []
            }),
        );
        let waiting =
            openrouter_account::Index::capture(runner.state(), &tracker)
                .unwrap();
        assert_eq!(waiting.view.phase, SignInPhase::Waiting);
        assert_eq!(waiting.view.attempt, first_attempt);
        assert!(waiting.view.can_cancel);
        assert!(waiting.view.has_signin_slot);

        let cancel = waiting
            .view
            .bind(Action::Cancel {
                attempt: first_attempt,
            })
            .unwrap();
        waiting.apply(runner.state_mut(), &mut tracker, &cancel);
        assert_eq!(
            take_openrouter_acts(runner.state_mut()),
            vec![json!({ "do": "cancel" })]
        );

        // Retry after cancel produces a fresh attempt and accepts synthetic callback.
        publish_openrouter(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "none" },
                "accounts": []
            }),
        );
        let retry_view =
            openrouter_account::Index::capture(runner.state(), &tracker)
                .unwrap();
        let retry = retry_view.view.bind(Action::SignIn {}).unwrap();
        retry_view.apply(runner.state_mut(), &mut tracker, &retry);
        assert_eq!(
            take_openrouter_acts(runner.state_mut()),
            vec![json!({ "do": "sign_in" })]
        );
        let second_attempt = tracker.attempt();
        assert!(second_attempt > first_attempt);

        assert!(openrouter_account::submit_callback(
            runner.state_mut(),
            &mut tracker,
            openrouter_account::PLUGIN,
            second_attempt,
            CALLBACK_CANARY,
        ));
        assert_eq!(
            take_openrouter_acts(runner.state_mut()),
            vec![json!({ "do": "callback", "url": CALLBACK_CANARY })]
        );

        // 2. Models placement: switch between two same-label accounts by exact opaque id, then sign out.
        runner.state_mut().navigate_workspace(Route::Models);
        publish_openrouter(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "connected", "account": "Work" },
                "accounts": [
                    { "id": "acc-first", "label": "Work", "signed_in": true, "active": true },
                    { "id": "acc-second", "label": "Work", "signed_in": true, "active": false }
                ]
            }),
        );
        let models =
            openrouter_account::Index::capture(runner.state(), &tracker)
                .expect("computer-local models view");
        assert_eq!(models.view.placement, Placement::Models);
        assert_eq!(models.view.phase, SignInPhase::Connected);
        assert_eq!(models.view.accounts.len(), 2);
        assert_eq!(models.view.accounts[0].label, "Work");
        assert_eq!(models.view.accounts[1].label, "Work");
        assert_ne!(models.view.accounts[0].id, models.view.accounts[1].id);
        assert_ne!(models.view.accounts[1].id, "acc-second");

        let target_id = models.view.accounts[1].id.clone();
        let switch = models
            .view
            .bind(Action::Switch { id: target_id })
            .expect("second same-label account binds");
        models.apply(runner.state_mut(), &mut tracker, &switch);
        assert_eq!(
            take_openrouter_acts(runner.state_mut()),
            vec![json!({ "do": "switch", "account": "acc-second" })]
        );

        let connected =
            openrouter_account::Index::capture(runner.state(), &tracker)
                .unwrap();
        let sign_out = connected.view.bind(Action::SignOut {}).unwrap();
        connected.apply(runner.state_mut(), &mut tracker, &sign_out);
        assert_eq!(
            take_openrouter_acts(runner.state_mut()),
            vec![json!({ "do": "sign_out" })]
        );
    }
}

#[test]
fn client_openrouter_account_rejects_late_callback_redacts_tokens_and_blocks_actual_phone()
 {
    let mut state = workspace(1440.0);
    publish_openrouter(
        &mut state,
        json!({
            "sign_in": {
                "state": "waiting",
                "url": AUTH_URL_CANARY,
                "token": TOKEN_CANARY
            },
            "api_key": TOKEN_CANARY,
            "accounts": [
                {
                    "id": "acc-secret",
                    "label": "Work",
                    "signed_in": true,
                    "active": true,
                    "api_key": TOKEN_CANARY
                }
            ]
        }),
    );
    state.navigate_workspace(openrouter_setup_route());
    state.install_local_root(fixture_root()).unwrap();
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    // 1. Token & callback URL redaction across projected View and accessibility tree.
    let mut tracker = openrouter_account::Tracker::default();
    let waiting =
        openrouter_account::Index::capture(runner.state(), &tracker).unwrap();
    tracker.sync(runner.state_mut(), Some(&waiting));
    let attempt = tracker.attempt();
    let serialized = serde_json::to_string(&waiting.view).unwrap();
    assert!(!serialized.contains(TOKEN_CANARY));
    assert!(!serialized.contains(AUTH_URL_CANARY));
    assert!(!serialized.contains("oauth2callback"));
    assert!(!serialized.contains("secret-pkce"));

    let a11y = runner.accessibility_json().to_string();
    assert!(!a11y.contains(TOKEN_CANARY));
    assert!(!a11y.contains(AUTH_URL_CANARY));

    // Failed error containing a token or callback URL must also be redacted.
    publish_openrouter(
        runner.state_mut(),
        json!({
            "sign_in": {
                "state": "failed",
                "error": format!("failed with {TOKEN_CANARY} at {CALLBACK_CANARY}")
            },
            "accounts": []
        }),
    );
    let failed =
        openrouter_account::Index::capture(runner.state(), &tracker).unwrap();
    let failed_json = serde_json::to_string(&failed.view).unwrap();
    assert!(!failed_json.contains(TOKEN_CANARY));
    assert!(!failed_json.contains(CALLBACK_CANARY));

    // 2. Late callback after cancel is rejected.
    publish_openrouter(
        runner.state_mut(),
        json!({
            "sign_in": { "state": "waiting", "url": AUTH_URL_CANARY },
            "accounts": []
        }),
    );
    let waiting =
        openrouter_account::Index::capture(runner.state(), &tracker).unwrap();
    tracker.sync(runner.state_mut(), Some(&waiting));
    let cancel_attempt = tracker.attempt();
    let cancel = waiting
        .view
        .bind(Action::Cancel {
            attempt: cancel_attempt,
        })
        .unwrap();
    waiting.apply(runner.state_mut(), &mut tracker, &cancel);
    take_openrouter_acts(runner.state_mut());
    assert!(!openrouter_account::submit_callback(
        runner.state_mut(),
        &mut tracker,
        openrouter_account::PLUGIN,
        cancel_attempt,
        CALLBACK_CANARY,
    ));
    assert!(take_openrouter_acts(runner.state_mut()).is_empty());

    // 3. Late callback after provider switch (OpenRouter -> ChatGPT -> OpenRouter) is rejected.
    publish_openrouter(
        runner.state_mut(),
        json!({
            "sign_in": { "state": "none" },
            "accounts": []
        }),
    );
    let idle =
        openrouter_account::Index::capture(runner.state(), &tracker).unwrap();
    let start = idle.view.bind(Action::SignIn {}).unwrap();
    idle.apply(runner.state_mut(), &mut tracker, &start);
    let pre_switch_attempt = tracker.attempt();
    take_openrouter_acts(runner.state_mut());

    runner.state_mut().navigate_workspace(chatgpt_setup_route());
    tracker.sync(runner.state_mut(), None);
    assert!(!openrouter_account::submit_callback(
        runner.state_mut(),
        &mut tracker,
        openrouter_account::PLUGIN,
        pre_switch_attempt,
        CALLBACK_CANARY,
    ));
    runner
        .state_mut()
        .navigate_workspace(openrouter_setup_route());
    assert!(!openrouter_account::submit_callback(
        runner.state_mut(),
        &mut tracker,
        openrouter_account::PLUGIN,
        pre_switch_attempt,
        CALLBACK_CANARY,
    ));
    assert!(take_openrouter_acts(runner.state_mut()).is_empty());

    // 4. Actual paired phone cannot read computer-only OpenRouter projection or dispatch callbacks.
    runner.state_mut().client_scope = Some(ClientScope {
        host: ReplicaId::from_bytes([80; 16]),
        pairing: "actual-phone".into(),
    });
    assert!(
        openrouter_account::Index::capture(runner.state(), &tracker).is_none()
    );
    assert!(!openrouter_account::submit_callback(
        runner.state_mut(),
        &mut tracker,
        openrouter_account::PLUGIN,
        attempt,
        CALLBACK_CANARY,
    ));
    assert!(take_openrouter_acts(runner.state_mut()).is_empty());
}
