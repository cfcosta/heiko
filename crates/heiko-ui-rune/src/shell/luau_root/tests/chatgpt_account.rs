use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::chatgpt_account::{
    AccountState,
    Action,
    Placement,
    SignInPhase,
};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{pairing::ClientScope, setup::SetupStep};
use serde_json::{Value, json};

use super::{harness::*, *};
use crate::shell::luau_root::chatgpt_account;

fn tracker_attempt(tracker: &chatgpt_account::Tracker) -> u64 {
    tracker.inner.lock().expect("chatgpt tracker").attempt()
}

fn submit_callback(
    state: &mut RuneShellState,
    tracker: &mut chatgpt_account::Tracker,
    provider: &str,
    attempt: u64,
    expected_account: Option<&str>,
    url: &str,
) -> bool {
    let mut guard = tracker.inner.lock().expect("chatgpt tracker");
    chatgpt_account::ADAPTER.submit_callback(
        state,
        &mut guard,
        provider,
        attempt,
        expected_account,
        url,
    )
}

const TOKEN_CANARY: &str = "sk-chatgpt-secret-canary-77410";
const CALLBACK_CANARY: &str =
    "http://localhost:1455/auth/callback?code=secret-chatgpt-code-55192";
const AUTH_URL_CANARY: &str = "https://auth.openai.com/oauth/authorize?redirect_uri=http://localhost:1455/auth/callback&code_challenge=secret-pkce-88201";

const ROOT: &str = r#"
local ui = require("heiko").ui
local chatgpt = require("chatgpt-account")
return ui.root { id = "window", render = function(window, nav, body, slots)
	if not window.chatgpt_account then
		return body
	end
	return chatgpt.render(window.chatgpt_account, window, nav, slots)
end }
"#;

fn publish_chatgpt(state: &mut RuneShellState, data: Value) {
    let mut catalog =
        state.with_workspace(|workspace| workspace.synced.catalog.clone());
    catalog
        .plugin_data
        .insert(chatgpt_account::PLUGIN.into(), PluginValue::from_json(data));
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
}

fn chatgpt_setup_route() -> Route {
    Route::Setup(SetupStep::Plugin {
        plugin: chatgpt_account::PLUGIN,
        step: chatgpt_account::STEP,
    })
}

fn openrouter_setup_route() -> Route {
    Route::Setup(SetupStep::Plugin {
        plugin: "heiko-openrouter",
        step: "sign-in",
    })
}

fn take_chatgpt_acts(state: &mut RuneShellState) -> Vec<Value> {
    state
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == chatgpt_account::PLUGIN =>
            {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn client_chatgpt_account_three_states_switch_reauth_consent_and_cancel() {
    for (width, height) in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut state = workspace(width);
        publish_chatgpt(
            &mut state,
            json!({
                "sign_in": { "state": "none" },
                "accounts": []
            }),
        );
        state.navigate_workspace(chatgpt_setup_route());
        install_package_root_with(
            &mut state,
            "chatgpt-fixture",
            ROOT,
            &["chatgpt-account"],
        );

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
            assert_eq!(rendered.owner.package.as_str(), "chatgpt-fixture");
            assert_eq!(rendered.owner.contribution.as_str(), "window");
        }

        let mut tracker = chatgpt_account::Tracker::default();

        // 1. Setup placement: initial sign-in uses consent=false, then cancel pending flow.
        let idle = chatgpt_account::Index::capture(runner.state(), &tracker)
            .expect("computer-local setup view");
        assert_eq!(idle.view.placement, Placement::Setup);
        assert_eq!(idle.view.phase, SignInPhase::Idle);
        assert!(idle.view.can_sign_in);
        assert!(!idle.view.can_enable_plan_use);

        let start = idle
            .view
            .bind(Action::SignIn {
                account: None,
                consent: false,
            })
            .expect("initial sign-in binds with consent=false");
        idle.apply(runner.state_mut(), &mut tracker, &start);
        assert_eq!(
            take_chatgpt_acts(runner.state_mut()),
            vec![json!({
                "do": "sign_in",
                "account": null,
                "consent": false
            })]
        );
        let first_attempt = tracker_attempt(&tracker);

        publish_chatgpt(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "waiting", "url": AUTH_URL_CANARY },
                "accounts": []
            }),
        );
        let waiting =
            chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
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
            take_chatgpt_acts(runner.state_mut()),
            vec![json!({ "do": "cancel" })]
        );

        // Setup PlanDisabled: explicit "Enable ChatGPT plan use" emits consent=true;
        // "Use another account" emits consent=false.
        publish_chatgpt(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "plan_disabled", "account": "alice@example.com" },
                "accounts": []
            }),
        );
        let plan_disabled =
            chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
        assert_eq!(plan_disabled.view.phase, SignInPhase::PlanDisabled);
        assert!(plan_disabled.view.can_enable_plan_use);
        assert!(plan_disabled.view.can_sign_in);
        let enable_setup = plan_disabled
            .view
            .bind(Action::SignIn {
                account: None,
                consent: true,
            })
            .expect("plan disabled setup binds consent=true");
        plan_disabled.apply(runner.state_mut(), &mut tracker, &enable_setup);
        assert_eq!(
            take_chatgpt_acts(runner.state_mut()),
            vec![json!({
                "do": "sign_in",
                "account": null,
                "consent": true
            })]
        );

        // Setup Connected: Continue advances setup stage.
        publish_chatgpt(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "connected", "account": "alice@example.com" },
                "accounts": []
            }),
        );
        let connected =
            chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
        assert_eq!(connected.view.phase, SignInPhase::Connected);
        assert!(connected.view.can_continue);
        let cont = connected.view.bind(Action::Continue {}).unwrap();
        connected.apply(runner.state_mut(), &mut tracker, &cont);
        assert_ne!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            chatgpt_setup_route(),
            "Continue advances past ChatGPT setup step"
        );

        // 2. Models placement: seed Plan, PlanDisabled, SignedOut; switch, reauth with
        // consent=true and consent=false, and sign out.
        runner.state_mut().navigate_workspace(Route::Models);
        publish_chatgpt(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "none" },
                "accounts": [
                    { "id": "acc-plan", "label": "work@example.com", "state": "Plan", "active": true },
                    { "id": "acc-disabled", "label": "personal@example.com", "state": "PlanDisabled", "active": false },
                    { "id": "acc-out", "label": "old@example.com", "state": "SignedOut", "active": false }
                ]
            }),
        );
        let models_plan =
            chatgpt_account::Index::capture(runner.state(), &tracker)
                .expect("computer-local models view");
        tracker.sync(runner.state_mut(), Some(&models_plan));
        assert_eq!(models_plan.view.placement, Placement::Models);
        assert_eq!(models_plan.view.phase, SignInPhase::Connected);
        assert_eq!(models_plan.view.accounts.len(), 3);
        assert_eq!(models_plan.view.accounts[0].state, AccountState::Plan);
        assert_eq!(
            models_plan.view.accounts[1].state,
            AccountState::PlanDisabled
        );
        assert_eq!(models_plan.view.accounts[2].state, AccountState::SignedOut);
        assert_ne!(models_plan.view.accounts[1].id, "acc-disabled");

        // Switch to second account (PlanDisabled) by exact opaque id.
        let second_id = models_plan.view.accounts[1].id.clone();
        let switch_second = models_plan
            .view
            .bind(Action::Switch {
                id: second_id.clone(),
            })
            .expect("second account binds");
        models_plan.apply(runner.state_mut(), &mut tracker, &switch_second);
        assert_eq!(
            take_chatgpt_acts(runner.state_mut()),
            vec![json!({ "do": "switch", "account": "acc-disabled" })]
        );

        // Host updates active account to PlanDisabled -> request reauth with consent=true.
        publish_chatgpt(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "none" },
                "accounts": [
                    { "id": "acc-plan", "label": "work@example.com", "state": "Plan", "active": false },
                    { "id": "acc-disabled", "label": "personal@example.com", "state": "PlanDisabled", "active": true },
                    { "id": "acc-out", "label": "old@example.com", "state": "SignedOut", "active": false }
                ]
            }),
        );
        let models_disabled =
            chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
        tracker.sync(runner.state_mut(), Some(&models_disabled));
        assert_eq!(models_disabled.view.phase, SignInPhase::PlanDisabled);
        assert!(models_disabled.view.can_enable_plan_use);
        assert!(!models_disabled.view.can_reauth);

        let enable = models_disabled
            .view
            .bind(Action::SignIn {
                account: Some(second_id),
                consent: true,
            })
            .expect("plan-disabled account binds consent=true");
        models_disabled.apply(runner.state_mut(), &mut tracker, &enable);
        assert_eq!(
            take_chatgpt_acts(runner.state_mut()),
            vec![json!({
                "do": "sign_in",
                "account": "acc-disabled",
                "consent": true
            })]
        );

        // Host updates active account to SignedOut -> request reauth with consent=false.
        publish_chatgpt(
            runner.state_mut(),
            json!({
                "sign_in": { "state": "none" },
                "accounts": [
                    { "id": "acc-plan", "label": "work@example.com", "state": "Plan", "active": false },
                    { "id": "acc-disabled", "label": "personal@example.com", "state": "PlanDisabled", "active": false },
                    { "id": "acc-out", "label": "old@example.com", "state": "SignedOut", "active": true }
                ]
            }),
        );
        let models_out =
            chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
        tracker.sync(runner.state_mut(), Some(&models_out));
        assert_eq!(models_out.view.phase, SignInPhase::Idle);
        assert!(!models_out.view.can_enable_plan_use);
        assert!(models_out.view.can_reauth);

        let third_id = models_out.view.accounts[2].id.clone();
        let reauth = models_out
            .view
            .bind(Action::SignIn {
                account: Some(third_id),
                consent: false,
            })
            .expect("signed-out account binds reauth with consent=false");
        models_out.apply(runner.state_mut(), &mut tracker, &reauth);
        assert_eq!(
            take_chatgpt_acts(runner.state_mut()),
            vec![json!({
                "do": "sign_in",
                "account": "acc-out",
                "consent": false
            })]
        );
    }
}

#[test]
fn client_chatgpt_account_drops_stale_attempt_and_blocks_consent_escalation_or_callback_leak()
 {
    let mut state = workspace(1440.0);
    publish_chatgpt(
        &mut state,
        json!({
            "sign_in": {
                "state": "waiting",
                "url": AUTH_URL_CANARY,
                "token": TOKEN_CANARY
            },
            "accounts": [
                {
                    "id": "acc-a",
                    "label": "alice@example.com",
                    "state": "PlanDisabled",
                    "active": true,
                    "access_token": TOKEN_CANARY
                },
                {
                    "id": "acc-b",
                    "label": "bob@example.com",
                    "state": "SignedOut",
                    "active": false
                }
            ]
        }),
    );
    state.navigate_workspace(Route::Models);
    install_package_root_with(
        &mut state,
        "chatgpt-fixture",
        ROOT,
        &["chatgpt-account"],
    );
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    // 1. Callback URL & token canaries never leak in View or accessibility tree.
    let mut tracker = chatgpt_account::Tracker::default();
    let waiting =
        chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
    tracker.sync(runner.state_mut(), Some(&waiting));
    let first_attempt = tracker_attempt(&tracker);
    let first_account =
        waiting.active_account_key.as_deref().map(str::to_owned);

    let serialized = serde_json::to_string(&waiting.view).unwrap();
    assert!(!serialized.contains(TOKEN_CANARY));
    assert!(!serialized.contains(AUTH_URL_CANARY));
    assert!(!serialized.contains("auth/callback"));
    assert!(!serialized.contains("secret-pkce"));

    let a11y = runner.accessibility_json().to_string();
    assert!(!a11y.contains(TOKEN_CANARY));
    assert!(!a11y.contains(AUTH_URL_CANARY));

    // Failed error containing token or callback URL is redacted.
    publish_chatgpt(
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
        chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
    let failed_json = serde_json::to_string(&failed.view).unwrap();
    assert!(!failed_json.contains(TOKEN_CANARY));
    assert!(!failed_json.contains(CALLBACK_CANARY));

    // 2. Switching active account during sign-in invalidates the earlier attempt
    // and rejects callbacks for the old attempt or old account.
    publish_chatgpt(
        runner.state_mut(),
        json!({
            "sign_in": { "state": "waiting", "url": AUTH_URL_CANARY },
            "accounts": [
                { "id": "acc-a", "label": "alice@example.com", "state": "PlanDisabled", "active": true },
                { "id": "acc-b", "label": "bob@example.com", "state": "SignedOut", "active": false }
            ]
        }),
    );
    let waiting_before_switch =
        chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
    tracker.sync(runner.state_mut(), Some(&waiting_before_switch));
    let pre_switch_attempt = tracker_attempt(&tracker);
    let pre_switch_account = waiting_before_switch
        .active_account_key
        .as_deref()
        .map(str::to_owned);
    let bob_id = waiting_before_switch.view.accounts[1].id.clone();

    let switch_to_bob = waiting_before_switch
        .view
        .bind(Action::Switch { id: bob_id })
        .unwrap();
    waiting_before_switch.apply(
        runner.state_mut(),
        &mut tracker,
        &switch_to_bob,
    );
    take_chatgpt_acts(runner.state_mut());

    // Host switches active account to Bob (SignedOut).
    publish_chatgpt(
        runner.state_mut(),
        json!({
            "sign_in": { "state": "none" },
            "accounts": [
                { "id": "acc-a", "label": "alice@example.com", "state": "PlanDisabled", "active": false },
                { "id": "acc-b", "label": "bob@example.com", "state": "SignedOut", "active": true }
            ]
        }),
    );
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        chatgpt_account::PLUGIN,
        pre_switch_attempt,
        pre_switch_account.as_deref(),
        CALLBACK_CANARY,
    ));
    assert!(take_chatgpt_acts(runner.state_mut()).is_empty());

    // 3. No consent escalation and no cross-account sign-out after switching accounts.
    let bob_view =
        chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
    assert_eq!(bob_view.view.phase, SignInPhase::Idle);
    assert!(!bob_view.view.can_enable_plan_use);
    assert_eq!(
        bob_view.view.bind(Action::SignIn {
            account: None,
            consent: true,
        }),
        None,
        "SignedOut account must not escalate consent to true"
    );
    let bob_sign_out = bob_view.view.bind(Action::SignOut {}).unwrap();

    // Switch back to Alice (Plan): Bob's sign-out binding must be rejected.
    publish_chatgpt(
        runner.state_mut(),
        json!({
            "sign_in": { "state": "none" },
            "accounts": [
                { "id": "acc-a", "label": "alice@example.com", "state": "Plan", "active": true },
                { "id": "acc-b", "label": "bob@example.com", "state": "SignedOut", "active": false }
            ]
        }),
    );
    let alice_plan =
        chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
    assert!(
        !alice_plan.admits(runner.state(), &bob_sign_out),
        "stale sign-out binding from Bob must not sign out Alice"
    );
    assert_eq!(
        alice_plan.view.bind(Action::SignIn {
            account: None,
            consent: true,
        }),
        None,
        "Plan account must not escalate consent to true"
    );

    // 4. Provider switch (ChatGPT -> OpenRouter -> ChatGPT) drops earlier attempt.
    runner.state_mut().navigate_workspace(chatgpt_setup_route());
    publish_chatgpt(
        runner.state_mut(),
        json!({
            "sign_in": { "state": "none" },
            "accounts": []
        }),
    );
    let setup_idle =
        chatgpt_account::Index::capture(runner.state(), &tracker).unwrap();
    let start = setup_idle
        .view
        .bind(Action::SignIn {
            account: None,
            consent: false,
        })
        .unwrap();
    setup_idle.apply(runner.state_mut(), &mut tracker, &start);
    let setup_attempt = tracker_attempt(&tracker);
    take_chatgpt_acts(runner.state_mut());

    runner
        .state_mut()
        .navigate_workspace(openrouter_setup_route());
    tracker.sync(runner.state_mut(), None);
    runner.state_mut().navigate_workspace(chatgpt_setup_route());
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        chatgpt_account::PLUGIN,
        setup_attempt,
        None,
        CALLBACK_CANARY,
    ));
    assert!(take_chatgpt_acts(runner.state_mut()).is_empty());

    // 5. Actual paired phone cannot read computer-only ChatGPT projection or dispatch callbacks.
    runner.state_mut().client_scope = Some(ClientScope {
        host: ReplicaId::from_bytes([81; 16]),
        pairing: "actual-phone".into(),
    });
    assert!(
        chatgpt_account::Index::capture(runner.state(), &tracker).is_none()
    );
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        chatgpt_account::PLUGIN,
        first_attempt,
        first_account.as_deref(),
        CALLBACK_CANARY,
    ));
    assert!(take_chatgpt_acts(runner.state_mut()).is_empty());
}
