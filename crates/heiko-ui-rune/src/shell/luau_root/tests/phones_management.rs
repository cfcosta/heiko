use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::PluginValue;
use serde_json::json;

use super::*;
use crate::shell::luau_root::phones_management;

const PHONES_ROOT: &str = r#"
local ui = require("heiko").ui
local phones = require("phones-management")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.phones_management then
        return phones.render(window.phones_management, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const PAIRING_URL: &str =
    "heiko://pair?host=100.84.12.7:7443&secret=PAIR-SECRET-9041";
const PAIRING_SECRET: &str = "PAIR-SECRET-9041";
const PAIRING_CERT: &str = "aa11:bb22:cc33";
const PAIRING_LINE: &str = "ee55";
const FRESH_EXPIRES_MS: i64 = 4_102_444_800_000; // 2100-01-01T00:00:00Z
const EXPIRED_MS: i64 = 1_000;

fn install_phones_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), PHONES_ROOT.into()),
                (
                    "phones-management".into(),
                    include_str!(
                        "../../../../../../client/default/src/phones-management.luau"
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

fn sample_code_json(expires: i64) -> serde_json::Value {
    json!({
        "text": PAIRING_URL,
        "address": "100.84.12.7:7443",
        "secret": PAIRING_SECRET,
        "certificate": PAIRING_CERT,
        "lines": ["aa11", "bb22", "cc33", "dd44", PAIRING_LINE, "ff66"],
        "expires": expires,
    })
}

fn phones_catalog(data: serde_json::Value) -> Catalog {
    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "heiko", []));
    catalog.plugin_data.insert(
        phones_management::PLUGIN.into(),
        PluginValue::from_json(data),
    );
    catalog
}

fn device_digest(raw_id: &str) -> String {
    canonical_digest(("phones-device", raw_id))
}

fn address_digest(ip: &str) -> String {
    canonical_digest(("phones-address", ip))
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
        .unwrap_or_else(|| panic!("missing phones control {key:?}"))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn count_key(runner: &RuneScreenRunner, key: &str) -> usize {
    runner
        .elements()
        .into_iter()
        .filter(|el| !el.exiting && el.key.as_deref() == Some(key))
        .count()
}

fn snapshot(runner: &RuneScreenRunner) -> Input {
    Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    )
    .0
}

fn setup_phones_runner(
    width: f32,
    initial_data: serde_json::Value,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(phones_catalog(initial_data))),
        1,
    );
    state.navigate_workspace(Route::Plugin {
        plugin: phones_management::PLUGIN.into(),
        page: phones_management::PAGE.into(),
        params: BTreeMap::new(),
    });
    state.take_workspace_events();
    install_phones_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("phones management root should be installed")
    };
    let live = live.clone();
    (runner, live)
}

fn push_phones_data(
    runner: &mut RuneScreenRunner,
    data: serde_json::Value,
    rev: u64,
) {
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(phones_catalog(data))),
        rev,
    );
    runner.invalidate();
    runner.settle();
}

#[test]
fn client_phones_management_enables_renders_single_qr_and_revokes_duplicate_name()
 {
    let dev_a = json!({
        "id": "dev-a",
        "name": "Pixel 9",
        "paired_at": "2026-09-30T12:03:11Z",
        "last_seen": "2026-10-01T08:15:00Z",
    });
    let dev_b = json!({
        "id": "dev-b",
        "name": "Pixel 9",
        "paired_at": "2026-10-02T09:15:00Z",
        "last_seen": "2026-10-02T10:00:00Z",
    });
    let addresses = json!([
        { "ip": "100.84.12.7", "label": "Tailscale" },
        { "ip": "192.168.1.42", "label": "wlan0" },
    ]);

    for width in [1440.0_f32, 390.0_f32] {
        let disabled = json!({
            "allowed": false,
            "addresses": addresses,
            "listening": null,
            "code": null,
            "paired": [dev_a, dev_b],
            "error": null,
        });
        let (mut runner, live) = setup_phones_runner(width, disabled);
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert!(has_key(&runner, "luau-window-root"));
        assert!(!has_key(&runner, "legacy-root-body"));
        match runner.root() {
            Choice::Installed(id) => {
                assert_eq!(id.package.as_str(), "heiko-default-root");
                assert_eq!(id.contribution.as_str(), "window");
            }
            Choice::Bundled => panic!("expected installed default root"),
        }
        assert_eq!(
            count_key(&runner, phones_management::QR_KEY),
            0,
            "no QR surface while disabled (width={width})"
        );

        // Enable phones -> emits PluginAct("heiko-phones", Allow { allow: true }).
        let allow_on = control_handle(&live, "phones-allow-on");
        live.lock().unwrap().press(runner.state_mut(), allow_on);
        let events = runner.state_mut().take_workspace_events();
        assert_eq!(
            events.len(),
            1,
            "expected one PluginAct for Allow: {events:?}"
        );
        match &events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, phones_management::PLUGIN);
                assert_eq!(action, &json!({ "act": "allow", "allow": true }));
            }
            other => panic!("expected PluginAct, got {other:?}"),
        }

        // Enabled with fresh pairing code -> trusted native slot renders exactly 1 QR surface.
        let enabled = json!({
            "allowed": true,
            "addresses": addresses,
            "listening": "100.84.12.7:7443",
            "code": sample_code_json(FRESH_EXPIRES_MS),
            "paired": [dev_a, dev_b],
            "error": null,
        });
        push_phones_data(&mut runner, enabled, 2);
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert_eq!(
            count_key(&runner, phones_management::QR_KEY),
            1,
            "trusted pairing display must render exactly one QR surface (width={width})"
        );

        // Switch listen address to wlan0 -> emits PluginAct ListenOn.
        let listen_key =
            format!("phones-listen-{}", address_digest("192.168.1.42"));
        let listen_wifi = control_handle(&live, &listen_key);
        live.lock().unwrap().press(runner.state_mut(), listen_wifi);
        let listen_events = runner.state_mut().take_workspace_events();
        assert_eq!(
            listen_events.len(),
            1,
            "expected ListenOn: {listen_events:?}"
        );
        match &listen_events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, phones_management::PLUGIN);
                assert_eq!(
                    action,
                    &json!({ "act": "listen-on", "ip": "192.168.1.42" })
                );
            }
            other => panic!("expected PluginAct, got {other:?}"),
        }

        // Reorder duplicate-named devices ([dev_b, dev_a]) and revoke dev-b by semantic ID.
        let reordered = json!({
            "allowed": true,
            "addresses": addresses,
            "listening": "100.84.12.7:7443",
            "code": sample_code_json(FRESH_EXPIRES_MS),
            "paired": [dev_b, dev_a],
            "error": null,
        });
        push_phones_data(&mut runner, reordered, 3);
        let revoke_key = format!("phones-revoke-{}", device_digest("dev-b"));
        let revoke_b = control_handle(&live, &revoke_key);
        live.lock().unwrap().press(runner.state_mut(), revoke_b);
        let revoke_events = runner.state_mut().take_workspace_events();
        assert_eq!(
            revoke_events.len(),
            1,
            "expected one Revoke PluginAct: {revoke_events:?}"
        );
        match &revoke_events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, phones_management::PLUGIN);
                assert_eq!(action, &json!({ "act": "revoke", "id": "dev-b" }));
            }
            other => panic!("expected PluginAct, got {other:?}"),
        }
    }
}

#[test]
fn client_phones_management_rejects_stale_revoke_hides_expired_and_blocks_phone_reach()
 {
    let dev_a = json!({
        "id": "dev-a",
        "name": "Pixel 9",
        "paired_at": "2026-09-30T12:03:11Z",
        "last_seen": "2026-10-01T08:15:00Z",
    });
    let dev_b = json!({
        "id": "dev-b",
        "name": "Pixel 9",
        "paired_at": "2026-10-02T09:15:00Z",
        "last_seen": null,
    });
    let enabled = json!({
        "allowed": true,
        "addresses": [{ "ip": "100.84.12.7", "label": "Tailscale" }],
        "listening": "100.84.12.7:7443",
        "code": sample_code_json(FRESH_EXPIRES_MS),
        "paired": [dev_a, dev_b],
        "error": null,
    });

    let (mut runner, live) = setup_phones_runner(1440.0, enabled);

    // 1. Zero pairing material in the Luau snapshot props JSON.
    let snap = snapshot(&runner);
    assert!(snap.phones_management.is_some());
    let props = snap.props().to_string();
    for secret in [PAIRING_URL, PAIRING_SECRET, PAIRING_CERT, PAIRING_LINE] {
        assert!(
            !props.contains(secret),
            "pairing material {secret:?} leaked into Luau props: {props}"
        );
    }

    // 2. Capture Revoke handle for dev-b, then replace dev-b before activation -> rejected!
    let revoke_key = format!("phones-revoke-{}", device_digest("dev-b"));
    let stale_revoke = control_handle(&live, &revoke_key);
    let replaced_dev_b = json!({
        "id": "dev-b",
        "name": "Pixel 9",
        "paired_at": "2026-10-05T14:00:00Z",
        "last_seen": null,
    });
    let after_replace = json!({
        "allowed": true,
        "addresses": [{ "ip": "100.84.12.7", "label": "Tailscale" }],
        "listening": "100.84.12.7:7443",
        "code": sample_code_json(FRESH_EXPIRES_MS),
        "paired": [dev_a, replaced_dev_b],
        "error": null,
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(phones_catalog(after_replace))),
        2,
    );
    live.lock().unwrap().press(runner.state_mut(), stale_revoke);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale revocation after device replacement must emit nothing"
    );

    // 3. Expired pairing code -> QR surface and pairing material are hidden.
    let expired = json!({
        "allowed": true,
        "addresses": [{ "ip": "100.84.12.7", "label": "Tailscale" }],
        "listening": "100.84.12.7:7443",
        "code": sample_code_json(EXPIRED_MS),
        "paired": [dev_a],
        "error": null,
    });
    push_phones_data(&mut runner, expired, 3);
    assert_eq!(
        count_key(&runner, phones_management::QR_KEY),
        0,
        "expired pairing code must not render a QR surface"
    );
    let rendered = format!("{:?}", runner.elements());
    for secret in [PAIRING_URL, PAIRING_SECRET, PAIRING_CERT, PAIRING_LINE] {
        assert!(
            !rendered.contains(secret),
            "expired pairing material {secret:?} must not appear in rendered elements"
        );
    }

    // 4. Unprivileged / remote phone cannot reach PhonesManagement or its pairing material.
    let fresh_again = json!({
        "allowed": true,
        "addresses": [{ "ip": "100.84.12.7", "label": "Tailscale" }],
        "listening": "100.84.12.7:7443",
        "code": sample_code_json(FRESH_EXPIRES_MS),
        "paired": [dev_a],
        "error": null,
    });
    push_phones_data(&mut runner, fresh_again, 4);
    let pre_phone_allow_off = control_handle(&live, "phones-allow-off");

    runner.state_mut().use_remote_legacy_pages();
    runner.state_mut().client_scope = Some(heiko_remote::outbox::ClientScope {
        host: ReplicaId::from_bytes([7; 16]),
        pairing: "paired-phone".to_owned(),
    });
    runner.invalidate();
    runner.settle();

    let phone_snap = snapshot(&runner);
    assert!(
        phone_snap.phones_management.is_none(),
        "unprivileged phone must not receive phones_management projection"
    );
    assert_eq!(
        count_key(&runner, phones_management::QR_KEY),
        0,
        "unprivileged phone must never render pairing QR"
    );
    let phone_props = phone_snap.props().to_string();
    let phone_elements = format!("{:?}", runner.elements());
    for secret in [PAIRING_URL, PAIRING_SECRET, PAIRING_CERT, PAIRING_LINE] {
        assert!(
            !phone_props.contains(secret) && !phone_elements.contains(secret),
            "pairing material {secret:?} leaked to remote phone"
        );
    }

    // Attempting to fire a previously captured computer handle on the phone emits nothing.
    live.lock()
        .unwrap()
        .press(runner.state_mut(), pre_phone_allow_off);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "computer-only phones handle must not fire once in remote phone scope"
    );
}
