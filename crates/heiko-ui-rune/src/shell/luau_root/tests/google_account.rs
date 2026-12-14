use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::google_account::{Action, Placement, SignInPhase};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{pairing::ClientScope, setup::SetupStep};
use serde_json::{Value, json};

use super::{harness::*, *};
use crate::shell::luau_root::google_account;

fn tracker_attempt(tracker: &google_account::Tracker) -> u64 {
    tracker.inner.lock().expect("google tracker").attempt()
}

fn submit_callback(
    state: &mut RuneShellState,
    tracker: &mut google_account::Tracker,
    provider: &str,
    attempt: u64,
    url: &str,
) -> bool {
    let mut guard = tracker.inner.lock().expect("google tracker");
    google_account::ADAPTER
        .submit_callback(state, &mut guard, provider, attempt, None, url)
}

const ACCESS_TOKEN_CANARY: &str = "ya29.a0secret-google-canary-88123";
const CLIENT_SECRET_CANARY: &str = "GOCSPX-secret-google-client-55901";
const CALLBACK_CANARY: &str =
    "http://127.0.0.1:8787/oauth2callback?code=secret-google-code-44210";
const AUTH_URL_CANARY: &str = "https://accounts.google.com/o/oauth2/v2/auth?redirect_uri=http://127.0.0.1:8787/oauth2callback&code_challenge=secret-google-pkce-77312";

const ROOT: &str = r#"
local ui = require("heiko").ui
local google = require("google-account")
return ui.root { id = "window", render = function(window, nav, body, slots)
	if not window.google_account then
		return body
	end
	return google.render(window.google_account, window, nav, slots)
end }
"#;

fn publish_google(state: &mut RuneShellState, data: Value) {
    let mut catalog =
        state.with_workspace(|workspace| workspace.synced.catalog.clone());
    catalog
        .plugin_data
        .insert(google_account::PLUGIN.into(), PluginValue::from_json(data));
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
}

fn google_setup_route() -> Route {
    Route::Setup(SetupStep::Plugin {
        plugin: google_account::PLUGIN,
        step: google_account::STEP,
    })
}

fn chatgpt_setup_route() -> Route {
    Route::Setup(SetupStep::Plugin {
        plugin: "heiko-chatgpt",
        step: "sign-in",
    })
}

fn take_google_acts(state: &mut RuneShellState) -> Vec<Value> {
    state
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == google_account::PLUGIN =>
            {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn client_google_account_signin_consent_cancel_and_switch_with_fake_provider() {
    for (width, height) in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut state = workspace(width);
        publish_google(
            &mut state,
            json!({
                "configured": false,
                "sign_in": { "state": "none" },
                "accounts": []
            }),
        );
        state.navigate_workspace(google_setup_route());
        install_package_root_with(
            &mut state,
            "google-fixture",
            ROOT,
            &["google-account"],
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
            assert_eq!(rendered.owner.package.as_str(), "google-fixture");
            assert_eq!(rendered.owner.contribution.as_str(), "window");
        }

        // 0. Unconfigured host cannot sign in.
        let mut tracker = google_account::Tracker::default();
        let unconfigured =
            google_account::Index::capture(runner.state(), &tracker)
                .expect("computer-local setup view");
        assert_eq!(unconfigured.view.placement, Placement::Setup);
        assert_eq!(unconfigured.view.phase, SignInPhase::Unconfigured);
        assert!(!unconfigured.view.configured);
        assert!(!unconfigured.view.can_sign_in);
        assert!(!unconfigured.view.can_retry_force_consent);
        assert!(
            unconfigured
                .view
                .bind(Action::SignIn {
                    force_consent: false
                })
                .is_none()
        );

        // 1. Setup placement: normal sign-in preserves force_consent=false, rejects force_consent=true.
        publish_google(
            runner.state_mut(),
            json!({
                "configured": true,
                "sign_in": { "state": "none" },
                "accounts": []
            }),
        );
        let idle =
            google_account::Index::capture(runner.state(), &tracker).unwrap();
        assert_eq!(idle.view.phase, SignInPhase::Idle);
        assert!(idle.view.can_sign_in);
        assert!(!idle.view.can_retry_force_consent);
        assert!(
            idle.view
                .bind(Action::SignIn {
                    force_consent: true
                })
                .is_none(),
            "idle sign-in must not escalate force_consent"
        );

        let sign_in = idle
            .view
            .bind(Action::SignIn {
                force_consent: false,
            })
            .unwrap();
        idle.apply(runner.state_mut(), &mut tracker, &sign_in);
        assert_eq!(
            take_google_acts(runner.state_mut()),
            vec![json!({ "do": "sign_in", "force_consent": false })]
        );
        let first_attempt = tracker_attempt(&tracker);

        // 2. Waiting -> Cancel.
        publish_google(
            runner.state_mut(),
            json!({
                "configured": true,
                "sign_in": { "state": "waiting", "url": AUTH_URL_CANARY },
                "accounts": []
            }),
        );
        let waiting =
            google_account::Index::capture(runner.state(), &tracker).unwrap();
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
            take_google_acts(runner.state_mut()),
            vec![json!({ "do": "cancel" })]
        );

        // 3. Failed -> retry preserves force_consent=true, then accepts synthetic callback.
        publish_google(
            runner.state_mut(),
            json!({
                "configured": true,
                "sign_in": { "state": "failed", "error": "OAuth consent required" },
                "accounts": []
            }),
        );
        let failed =
            google_account::Index::capture(runner.state(), &tracker).unwrap();
        assert_eq!(failed.view.phase, SignInPhase::Failed);
        assert!(failed.view.can_retry_force_consent);
        assert!(!failed.view.can_sign_in);
        let retry = failed
            .view
            .bind(Action::SignIn {
                force_consent: true,
            })
            .expect("retry after failure binds force_consent=true");
        failed.apply(runner.state_mut(), &mut tracker, &retry);
        assert_eq!(
            take_google_acts(runner.state_mut()),
            vec![json!({ "do": "sign_in", "force_consent": true })]
        );
        let second_attempt = tracker_attempt(&tracker);
        assert!(second_attempt > first_attempt);

        assert!(submit_callback(
            runner.state_mut(),
            &mut tracker,
            google_account::PLUGIN,
            second_attempt,
            CALLBACK_CANARY,
        ));
        assert_eq!(
            take_google_acts(runner.state_mut()),
            vec![json!({ "do": "callback", "url": CALLBACK_CANARY })]
        );

        // 4. Models placement: summary, add account (force_consent=false), switch by exact opaque id, sign out.
        runner.state_mut().navigate_workspace(Route::Models);
        publish_google(
            runner.state_mut(),
            json!({
                "configured": true,
                "sign_in": { "state": "connected", "account": "me@example.com" },
                "accounts": [
                    { "id": "acc-first", "label": "me@example.com", "signed_in": true, "active": true },
                    { "id": "acc-second", "label": "me@example.com", "signed_in": true, "active": false },
                    { "id": "acc-expired", "label": "old@example.com", "signed_in": false, "active": false }
                ]
            }),
        );
        let models = google_account::Index::capture(runner.state(), &tracker)
            .expect("computer-local models view");
        assert_eq!(models.view.placement, Placement::Models);
        assert_eq!(models.view.phase, SignInPhase::Connected);
        assert_eq!(
            models.view.summary,
            "Runs use Google AI Ultra (me@example.com)"
        );
        assert_eq!(models.view.accounts.len(), 3);
        assert_ne!(models.view.accounts[0].id, models.view.accounts[1].id);
        assert_ne!(models.view.accounts[1].id, "acc-second");

        // Expired account entry cannot be switched to.
        assert!(
            models
                .view
                .bind(Action::Switch {
                    id: models.view.accounts[2].id.clone(),
                })
                .is_none()
        );

        let target_id = models.view.accounts[1].id.clone();
        let switch = models
            .view
            .bind(Action::Switch { id: target_id })
            .expect("second same-label account binds");
        models.apply(runner.state_mut(), &mut tracker, &switch);
        assert_eq!(
            take_google_acts(runner.state_mut()),
            vec![json!({ "do": "switch", "account": "acc-second" })]
        );

        let connected =
            google_account::Index::capture(runner.state(), &tracker).unwrap();
        let sign_out = connected.view.bind(Action::SignOut {}).unwrap();
        connected.apply(runner.state_mut(), &mut tracker, &sign_out);
        assert_eq!(
            take_google_acts(runner.state_mut()),
            vec![json!({ "do": "sign_out" })]
        );
    }
}

#[test]
fn client_google_account_rejects_stale_wrong_provider_callback_and_hides_canary_from_phone()
 {
    let mut state = workspace(1440.0);
    publish_google(
        &mut state,
        json!({
            "configured": true,
            "sign_in": {
                "state": "waiting",
                "url": AUTH_URL_CANARY,
                "access_token": ACCESS_TOKEN_CANARY
            },
            "client_secret": CLIENT_SECRET_CANARY,
            "accounts": [
                {
                    "id": "acc-secret",
                    "label": "me@example.com",
                    "signed_in": true,
                    "active": true,
                    "access_token": ACCESS_TOKEN_CANARY
                },
                {
                    "id": "acc-expired",
                    "label": "expired@example.com",
                    "signed_in": false,
                    "active": false
                }
            ]
        }),
    );
    state.navigate_workspace(google_setup_route());
    install_package_root_with(
        &mut state,
        "google-fixture",
        ROOT,
        &["google-account"],
    );
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    // 1. Credential canary redaction across projected View and accessibility tree.
    let mut tracker = google_account::Tracker::default();
    let waiting =
        google_account::Index::capture(runner.state(), &tracker).unwrap();
    tracker.sync(runner.state_mut(), Some(&waiting));
    let attempt = tracker_attempt(&tracker);
    let serialized = serde_json::to_string(&waiting.view).unwrap();
    for canary in [
        ACCESS_TOKEN_CANARY,
        CLIENT_SECRET_CANARY,
        AUTH_URL_CANARY,
        "oauth2callback",
        "secret-google-pkce",
    ] {
        assert!(!serialized.contains(canary), "view leaked {canary}");
    }

    let a11y = runner.accessibility_json().to_string();
    for canary in [ACCESS_TOKEN_CANARY, CLIENT_SECRET_CANARY, AUTH_URL_CANARY] {
        assert!(!a11y.contains(canary), "a11y leaked {canary}");
    }

    // Failed error containing tokens or callback URL must be redacted.
    publish_google(
        runner.state_mut(),
        json!({
            "configured": true,
            "sign_in": {
                "state": "failed",
                "error": format!("failed with {ACCESS_TOKEN_CANARY} and {CLIENT_SECRET_CANARY} at {CALLBACK_CANARY}")
            },
            "accounts": []
        }),
    );
    let failed =
        google_account::Index::capture(runner.state(), &tracker).unwrap();
    let failed_json = serde_json::to_string(&failed.view).unwrap();
    assert!(!failed_json.contains(ACCESS_TOKEN_CANARY));
    assert!(!failed_json.contains(CLIENT_SECRET_CANARY));
    assert!(!failed_json.contains(CALLBACK_CANARY));

    // 2. Wrong-provider callback and late callback after cancel are rejected.
    publish_google(
        runner.state_mut(),
        json!({
            "configured": true,
            "sign_in": { "state": "waiting", "url": AUTH_URL_CANARY },
            "accounts": []
        }),
    );
    let waiting =
        google_account::Index::capture(runner.state(), &tracker).unwrap();
    tracker.sync(runner.state_mut(), Some(&waiting));
    let active_attempt = tracker_attempt(&tracker);
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        "heiko-openrouter",
        active_attempt,
        CALLBACK_CANARY,
    ));
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        "heiko-chatgpt",
        active_attempt,
        CALLBACK_CANARY,
    ));
    assert!(take_google_acts(runner.state_mut()).is_empty());

    let cancel = waiting
        .view
        .bind(Action::Cancel {
            attempt: active_attempt,
        })
        .unwrap();
    waiting.apply(runner.state_mut(), &mut tracker, &cancel);
    take_google_acts(runner.state_mut());
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        google_account::PLUGIN,
        active_attempt,
        CALLBACK_CANARY,
    ));
    assert!(take_google_acts(runner.state_mut()).is_empty());

    // 3. Stale callback after provider switch (Google -> ChatGPT -> Google) is rejected.
    publish_google(
        runner.state_mut(),
        json!({
            "configured": true,
            "sign_in": { "state": "none" },
            "accounts": []
        }),
    );
    let idle =
        google_account::Index::capture(runner.state(), &tracker).unwrap();
    let start = idle
        .view
        .bind(Action::SignIn {
            force_consent: false,
        })
        .unwrap();
    idle.apply(runner.state_mut(), &mut tracker, &start);
    let pre_switch_attempt = tracker_attempt(&tracker);
    take_google_acts(runner.state_mut());

    runner.state_mut().navigate_workspace(chatgpt_setup_route());
    tracker.sync(runner.state_mut(), None);
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        google_account::PLUGIN,
        pre_switch_attempt,
        CALLBACK_CANARY,
    ));
    runner.state_mut().navigate_workspace(google_setup_route());
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        google_account::PLUGIN,
        pre_switch_attempt,
        CALLBACK_CANARY,
    ));
    assert!(take_google_acts(runner.state_mut()).is_empty());

    // 4. Phone preview and paired phone hide computer-only Google projection and block callbacks.
    runner.state_mut().phone_preview = true;
    assert!(google_account::Index::capture(runner.state(), &tracker).is_none());
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        google_account::PLUGIN,
        attempt,
        CALLBACK_CANARY,
    ));
    runner.state_mut().phone_preview = false;

    runner.state_mut().client_scope = Some(ClientScope {
        host: ReplicaId::from_bytes([81; 16]),
        pairing: "actual-phone".into(),
    });
    assert!(google_account::Index::capture(runner.state(), &tracker).is_none());
    assert!(!submit_callback(
        runner.state_mut(),
        &mut tracker,
        google_account::PLUGIN,
        attempt,
        CALLBACK_CANARY,
    ));
    assert!(take_google_acts(runner.state_mut()).is_empty());
}
