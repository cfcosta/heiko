use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    composer_slash::{Action, CommandOwner},
};
use heiko_ui_client_luau::bundle::Approval;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    registry::CommandInfo,
    wire::{Built, Layout, View as WireView, ViewKey},
};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use rune::{Ime, Key, KeyEvent, Mods};

use super::{
    super::composer_slash::{
        ComposerSlash,
        PROVIDER_POPOVER_SLOT,
        SlashCursor,
    },
    *,
};

const COMPOSER_SLASH_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#;

const BASELINE_COMPOSER: &str = r#"
local ui = require("heiko").ui
return ui.replace.composer({
    id = "composer",
    render = function(props, base)
        local spacing = if props.compact or props.mode == "preview" then "small" else "normal"
        return ui.style(ui.stack({ base }), { spacing = spacing })
    end,
})
"#;

fn default_composer_identity() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("composer"),
    }
}

fn verified_bundle(package: &str, source: &str) -> Verified {
    let metadata = Metadata {
        package: PackageId::new(package),
        api: ApiVersion::V1,
        version: "0.1.0".into(),
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    };
    let digest = bundle_digest(source.as_bytes());
    let digest = (0..digest.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let mut bytes = HEADER.to_vec();
    for field in [
        serde_json::to_vec(&metadata).unwrap().as_slice(),
        b"{}",
        &1u64.to_be_bytes(),
        metadata.entry.as_bytes(),
        &digest,
        source.as_bytes(),
    ] {
        bytes.extend((field.len() as u64).to_be_bytes());
        bytes.extend(field);
    }
    Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap()
}

fn install_composer_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [("client".into(), COMPOSER_SLASH_ROOT.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
    let archive = verified_bundle("heiko-default-root", BASELINE_COMPOSER);
    let pins = BTreeMap::new();
    state
        .mount_client_child_package(
            &archive,
            &Approval {
                package: &archive.metadata().package,
                digest: archive.digest(),
                pins: &pins,
            },
        )
        .unwrap();
    state
        .set_client_composer_override(Some(default_composer_identity()))
        .unwrap();
}

fn key_event(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::default(),
    }
}

fn capture_slash(
    state: &RuneShellState,
    compact: bool,
    cursor: &SlashCursor,
) -> ComposerSlash {
    state
        .with_workspace(|ws| ComposerSlash::capture(state, ws, compact, cursor))
}

#[test]
fn client_composer_slash_unicode_draft_preserved_across_escape_tap_away_and_project_switch()
 {
    let mut state = workspace(1440.0);
    install_composer_root(&mut state);
    state.navigate_workspace(Route::NewRun);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    assert_eq!(
        runner.state().active_composer_owner(),
        Some(default_composer_identity())
    );

    let unicode_draft = "keep café 並行";
    runner.click("composer-input").unwrap();
    runner.ime(Ime::Commit(unicode_draft.into()));
    runner.state_mut().take_workspace_events();
    assert_eq!(runner.state().composer_text(), unicode_draft);

    // Open slash toolbar popover via button; Escape closes it without touching draft.
    runner.click("composer-slash-btn").unwrap();
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some("slash-popover"))
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    runner.send_key(key_event(Key::Escape));
    assert!(
        !runner
            .elements()
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some("slash-popover"))
    );
    assert_eq!(
        runner.state().composer_text().as_bytes(),
        unicode_draft.as_bytes()
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Open again and tap outside; Unicode draft stays intact byte-for-byte.
    runner.click("composer-slash-btn").unwrap();
    runner.click_xy(5.0, 5.0);
    assert!(
        !runner
            .elements()
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some("slash-popover"))
    );
    assert_eq!(
        runner.state().composer_text().as_bytes(),
        unicode_draft.as_bytes()
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Switch project and return; owning draft survives byte-for-byte.
    runner.state_mut().select_workspace_project(&"home".into());
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.settle();
    assert_eq!(runner.state().composer_text(), "");

    runner.state_mut().select_workspace_project(&"work".into());
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.settle();
    assert_eq!(
        runner.state().composer_text().as_bytes(),
        unicode_draft.as_bytes()
    );
}

#[test]
fn client_composer_slash_plugin_command_dispatches_once_and_rejects_removed_or_revoked()
 {
    let mut state = workspace(1440.0);
    state.use_remote_legacy_pages();
    state.navigate_workspace(Route::NewRun);
    let layout = Layout::of(false, state.screen_width());
    let work_key = ViewKey {
        view: WireView::Commands {
            project: Some("work".into()),
        },
        layout,
    };
    state.apply_host_update(
        &HostUpdate::Views {
            answers: vec![(
                work_key.clone(),
                Built::Commands {
                    commands: vec![
                        (
                            "heiko-deploy".into(),
                            CommandInfo {
                                name: "deploy".into(),
                                hint: "Deploy active branch".into(),
                                args: String::new(),
                                icon: Icon::Terminal,
                                popover: false,
                            },
                        ),
                        (
                            "heiko-deploy".into(),
                            CommandInfo {
                                name: "env".into(),
                                hint: "Pick target environment".into(),
                                args: "<env>".into(),
                                icon: Icon::Terminal,
                                popover: true,
                            },
                        ),
                    ],
                },
            )],
        },
        1,
    );
    state.take_workspace_events();

    let mut cursor = SlashCursor::default();
    state.set_composer_text("/dep");
    let slash = capture_slash(&state, false, &cursor);
    assert!(slash.view.open);
    assert_eq!(slash.view.items.len(), 1);
    assert_eq!(slash.view.items[0].name, "/deploy");
    assert_eq!(
        slash.view.items[0].owner,
        CommandOwner {
            package: "heiko-deploy".into(),
            plugin: Some("heiko-deploy".into()),
        }
    );
    assert_eq!(slash.view.items[0].popover_mount, None);

    // Project `home` does not see `work`'s plugin command.
    state.select_workspace_project(&"home".into());
    let home_slash = capture_slash(&state, false, &cursor);
    assert!(!home_slash.view.open);
    assert!(home_slash.view.items.is_empty());

    // Switch back to `work` and accept `/deploy` once.
    state.select_workspace_project(&"work".into());
    state.set_composer_text("/dep");
    state.take_workspace_events();
    let slash = capture_slash(&state, false, &cursor);
    let binding = slash
        .view
        .bind(Action::Select {
            name: "/deploy".into(),
        })
        .expect("offered plugin command binds");
    assert!(slash.apply(&mut state, &binding, &mut cursor, false));
    assert_eq!(state.composer_text(), "");

    let events = state.take_workspace_events();
    let plugin_acts: Vec<_> = events
        .iter()
        .filter(|ev| matches!(ev, WorkspaceEvent::PluginAct { .. }))
        .collect();
    assert_eq!(
        plugin_acts.len(),
        1,
        "accepted command must dispatch exactly once: {events:?}"
    );
    assert!(matches!(
        plugin_acts[0],
        WorkspaceEvent::PluginAct { plugin, action, .. }
            if plugin == "heiko-deploy"
                && action.get("command").and_then(|v| v.as_str()) == Some("deploy")
    ));
    assert!(events.iter().all(|ev| !matches!(
        ev,
        WorkspaceEvent::Say { .. } | WorkspaceEvent::NewRun { .. }
    )));

    // Replaying the stale binding after consumption emits nothing.
    let after = capture_slash(&state, false, &cursor);
    assert!(!after.admits(&binding));
    assert!(!after.apply(&mut state, &binding, &mut cursor, false));
    assert!(state.take_workspace_events().is_empty());

    // Provider-owned popover command preserves popover_mount and inserts `/env `.
    state.set_composer_text("/en");
    let env_slash = capture_slash(&state, false, &cursor);
    assert_eq!(
        env_slash.view.items[0].popover_mount.as_deref(),
        Some(PROVIDER_POPOVER_SLOT)
    );
    let env_binding = env_slash
        .view
        .bind(Action::Select {
            name: "/env".into(),
        })
        .expect("popover command binds");
    assert!(env_slash.apply(&mut state, &env_binding, &mut cursor, false));
    assert_eq!(state.composer_text(), "/env ");
    assert!(
        state
            .take_workspace_events()
            .iter()
            .all(|ev| !matches!(ev, WorkspaceEvent::PluginAct { .. }))
    );

    // Removing / revoking `/deploy` before activation rejects it with zero side effects.
    state.set_composer_text("/dep");
    let before_revoke = capture_slash(&state, false, &cursor);
    let stale_deploy = before_revoke
        .view
        .bind(Action::Select {
            name: "/deploy".into(),
        })
        .expect("binds before revocation");
    state.apply_host_update(
        &HostUpdate::Views {
            answers: vec![(
                work_key,
                Built::Commands {
                    commands: Vec::new(),
                },
            )],
        },
        2,
    );
    state.take_workspace_events();
    assert!(!before_revoke.apply(
        &mut state,
        &stale_deploy,
        &mut cursor,
        false
    ));
    assert_eq!(
        state.composer_text(),
        "/dep",
        "revoked command must not consume draft"
    );
    assert!(
        state.take_workspace_events().is_empty(),
        "revoked command must not dispatch any action"
    );
}

#[test]
fn client_composer_slash_ime_enter_does_not_consume_or_dispatch_or_insert_newline()
 {
    let mut state = workspace(1440.0);
    state.navigate_workspace(Route::NewRun);
    state.set_composer_text("/clear");
    state.take_workspace_events();

    let mut cursor = SlashCursor::default();
    let slash = capture_slash(&state, false, &cursor);
    assert!(slash.view.open);
    assert_eq!(slash.view.items[0].name, "/clear");

    // Start active IME preedit composition.
    state
        .composer
        .ime(&Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
    assert!(state.composer.is_composing());

    // Enter during IME composition must not consume draft, dispatch, or insert newline.
    let handled = slash.handle_key_preview(
        &mut state,
        &key_event(Key::Enter),
        &mut cursor,
        false,
    );
    assert!(!handled);
    assert!(!slash.apply_select(&mut state, "/clear", &mut cursor, false));
    assert!(state.composer.is_composing());
    assert_eq!(state.composer_text(), "/clear");
    assert!(!state.composer_text().contains('\n'));
    assert!(state.take_workspace_events().is_empty());
    assert_eq!(state.with_workspace(|ws| ws.route().clone()), Route::NewRun);
}

#[test]
fn client_composer_slash_keyboard_traversal_and_builtin_consumption() {
    let mut state = workspace(1440.0);
    state.navigate_workspace(Route::NewRun);
    state.set_composer_text("/");
    state.take_workspace_events();

    let mut cursor = SlashCursor::default();
    let slash = capture_slash(&state, false, &cursor);
    assert!(slash.view.open);
    assert_eq!(slash.view.active_index, Some(0));
    assert_eq!(slash.view.items[0].name, "/goal");

    // Arrow Down / Up traverse suggestions cleanly.
    assert!(slash.handle_key_preview(
        &mut state,
        &key_event(Key::Down),
        &mut cursor,
        false
    ));
    let slash = capture_slash(&state, false, &cursor);
    assert_eq!(slash.view.active_index, Some(1));
    assert_eq!(slash.view.items[1].name, "/plan");

    assert!(slash.handle_key_preview(
        &mut state,
        &key_event(Key::Up),
        &mut cursor,
        false
    ));
    let slash = capture_slash(&state, false, &cursor);
    assert_eq!(slash.view.active_index, Some(0));

    // Selecting `/goal` inserts `/goal ` without emitting Say/NewRun.
    assert!(slash.handle_key_preview(
        &mut state,
        &key_event(Key::Enter),
        &mut cursor,
        false
    ));
    assert_eq!(state.composer_text(), "/goal ");
    assert!(state.take_workspace_events().iter().all(|ev| !matches!(
        ev,
        WorkspaceEvent::Say { .. } | WorkspaceEvent::NewRun { .. }
    )));

    // Selecting `/models` consumes the draft and navigates to Models.
    state.set_composer_text("/mo");
    let slash = capture_slash(&state, false, &cursor);
    assert_eq!(slash.view.items.len(), 1);
    assert_eq!(slash.view.items[0].name, "/models");
    assert!(slash.handle_key_preview(
        &mut state,
        &key_event(Key::Enter),
        &mut cursor,
        false
    ));
    assert_eq!(state.composer_text(), "");
    assert_eq!(state.with_workspace(|ws| ws.route().clone()), Route::Models);
}
