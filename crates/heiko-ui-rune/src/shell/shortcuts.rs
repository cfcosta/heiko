//! Ordered handling of keys that Rune's native controls pass to the window.

use std::sync::Arc;

use heiko_ui_client::{
    binding::{Handle, LocalControl},
    plan::NodeKey,
};
use heiko_ui_client_luau::root::{Frame, Shortcut};
use rune::{Chord, ChordKey, ChordMod, Key, KeyEvent, KeyPlatform, Tx};

use super::root::ActiveRoot;
use crate::{
    machines::ShellOverlay,
    state::{RuneShellState, ShellAction},
};

pub(super) struct Specification {
    pub chord: Chord,
    control: NodeKey,
}

pub(super) struct Binding {
    pub chord: Chord,
    pub control: String,
    pub handle: Handle,
}

impl Specification {
    pub(super) fn parse(entries: &[Shortcut]) -> Result<Vec<Self>, String> {
        let platform = KeyPlatform::current();
        let mut result = Vec::<Self>::new();
        for entry in entries {
            let chord = Chord::parse(&entry.chord)
                .map_err(|error| error.to_string())?;
            let held = chord.mods_on(platform);
            let reserved = match chord.key() {
                ChordKey::Escape
                | ChordKey::Tab
                | ChordKey::Enter
                | ChordKey::Backspace
                | ChordKey::BrowserBack
                | ChordKey::BrowserForward => true,
                ChordKey::Left => held.contains(&ChordMod::Alt),
                ChordKey::Char(key) => {
                    held.contains(&ChordMod::Primary)
                        && matches!(
                            key,
                            'a' | 'c' | 'q' | 'v' | 'w' | 'x' | 'y' | 'z'
                        )
                }
                _ => false,
            };
            if reserved {
                return Err(format!(
                    "shortcut {:?} is reserved for native input",
                    entry.chord
                ));
            }
            if result
                .iter()
                .any(|prior| prior.chord.same_keys(&chord, platform))
            {
                return Err(format!(
                    "duplicate shortcut {:?} on this platform",
                    entry.chord
                ));
            }
            result.push(Self {
                chord,
                control: entry.control.clone(),
            });
        }
        Ok(result)
    }

    pub(super) fn select<'a>(
        entries: &[Self],
        frame: &'a Frame,
    ) -> Result<Vec<(Chord, &'a LocalControl)>, String> {
        let mut matches = Vec::new();
        for entry in entries {
            let mut controls = frame
                .targets
                .keys()
                .filter(|control| control.key == entry.control);
            if let Some(control) = controls.next() {
                if controls.next().is_some() {
                    return Err(format!(
                        "shortcut {:?} names an ambiguous control {:?}",
                        entry.chord, entry.control.0
                    ));
                }
                matches.push((entry.chord, control));
            }
        }
        Ok(matches)
    }
}

pub(super) fn activate_client(
    state: &mut RuneShellState,
    event: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if has_overlay(state) || tx.text_focused() || reserved(event) {
        return false;
    }
    let ActiveRoot::Installed {
        client: Some(client),
        ..
    } = &state.window_root
    else {
        return false;
    };
    let client = Arc::clone(client);
    client
        .lock()
        .expect("client root")
        .shortcut(state, event, tx)
}

impl RuneShellState {
    /// Current live control keys and their platform labels for accessibility.
    pub fn client_shortcut_labels(&self) -> Vec<(String, String)> {
        let ActiveRoot::Installed {
            client: Some(client),
            ..
        } = &self.window_root
        else {
            return Vec::new();
        };
        client.lock().expect("client root").shortcut_labels()
    }
}

pub(super) fn handle(
    state: &mut RuneShellState,
    event: &KeyEvent,
    tx: Option<&mut Tx>,
) -> bool {
    let overlay = has_overlay(state);
    if overlay && matches!(event.key, Key::Escape) {
        state.apply(ShellAction::DismissTopOverlay);
        return true;
    }

    if reserved(event) {
        return false;
    }
    let Some(action) = bundled(event) else {
        return false;
    };
    let focus = if matches!(
        action,
        ShellAction::Navigate(heiko_ui_state::route::Route::NewRun)
    ) {
        state.open_new_work()
    } else {
        state.apply(action);
        None
    };
    if let Some(key) = focus
        && let Some(tx) = tx
    {
        tx.focus_when_shown(key, false);
    }
    true
}

pub(super) fn has_overlay(state: &RuneShellState) -> bool {
    state.overlay != ShellOverlay::None
        || state.composer_popover.is_open()
        || !state.slash_suggestions().is_empty()
}

fn command(event: &KeyEvent, key: char) -> bool {
    event.is_command(key)
        || ((event.mods.ctrl || event.mods.cmd)
            && matches!(&event.key, Key::Text(text) if text.len() == 1
                && text.as_bytes()[0].eq_ignore_ascii_case(&(key as u8))))
}

fn reserved(event: &KeyEvent) -> bool {
    matches!(event.key, Key::Tab)
        || ['a', 'c', 'q', 'v', 'w', 'x', 'y', 'z']
            .into_iter()
            .any(|key| command(event, key))
}

fn bundled(event: &KeyEvent) -> Option<ShellAction> {
    if command(event, 'k') {
        Some(ShellAction::ToggleSearch)
    } else if command(event, 'n') {
        Some(ShellAction::Navigate(heiko_ui_state::route::Route::NewRun))
    } else if matches!(event.key, Key::Left) && event.mods.alt {
        Some(ShellAction::GoBack)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        ContributionId,
        PackageId,
    };
    use rune::Mods;

    use super::*;
    use crate::{
        RuneScreenRunner,
        machines::ComposerPopover,
        shell::root::{Catalog, Choice},
    };

    fn key(key: Key) -> KeyEvent {
        KeyEvent {
            key,
            mods: Mods::default(),
        }
    }

    fn press(key: char, cmd: bool) -> KeyEvent {
        KeyEvent {
            key: Key::Text(key.to_string()),
            mods: Mods {
                ctrl: !cmd,
                cmd,
                ..Mods::default()
            },
        }
    }

    fn window_state() -> RuneShellState {
        use heiko_ui_state::{
            catalog::{Catalog, OwnerCatalog},
            update::HostUpdate,
        };
        let mut state = RuneShellState::new_workspace(1440.0);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                owners: Some(OwnerCatalog::new([
                    (heiko_ui_plugin::OwnerId::Personal, "Work"),
                    (
                        "agent-0199b283-f06a-722b-8c75-476700ee1002"
                            .parse()
                            .unwrap(),
                        "Home",
                    ),
                ])),
                ..Default::default()
            })),
            0,
        );
        state.select_owner(heiko_ui_plugin::OwnerId::Personal);
        state.navigate_workspace(heiko_ui_state::route::Route::inbox());
        state.take_workspace_events();
        state
    }

    fn install(
        catalog: &mut Catalog,
        name: &str,
        declaration: &str,
        content: &str,
    ) -> Choice {
        let identity = ClientContribution {
            package: PackageId::new(name),
            contribution: ContributionId::new("layout"),
            api: ApiVersion::V1,
        };
        let source = format!(
            r#"
local h = require("heiko")
return h.ui.root {{
    id = "layout",
    shortcuts = {declaration},
    render = function(window, nav, _, children)
        {content}
    end,
}}
"#
        );
        catalog
            .register_luau(
                identity.clone(),
                1,
                [("client".into(), source)].into(),
                "client".into(),
            )
            .unwrap();
        Choice::Installed(identity)
    }

    fn live_button(runner: &RuneScreenRunner, label: &str) -> String {
        runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting && element.label.as_deref() == Some(label)
            })
            .and_then(|element| element.key)
            .expect("live client control")
    }

    #[test]
    fn client_shortcut_sdk_keyboard_pointer_and_accessibility_share_the_live_target()
     {
        const CONTROL: &str = r#"
return h.ui.button("Select Home", nav.owner("agent-0199b283-f06a-722b-8c75-476700ee1002"), "switch-home")
"#;
        let mut catalog = Catalog::default();
        for (name, chord) in [("first", "mod+j"), ("second", "f8")] {
            let root = install(
                &mut catalog,
                name,
                &format!(
                    r#"{{ {{ chord = "{chord}", control = "switch-home" }} }}"#
                ),
                CONTROL,
            );
            let mut results = Vec::new();
            for input in [
                SourceOfTest::Pointer,
                SourceOfTest::Keyboard,
                SourceOfTest::Accessibility,
            ] {
                let mut runner = RuneScreenRunner::with_root(
                    window_state(),
                    (1440.0, 900.0),
                    &catalog,
                    &root,
                )
                .unwrap();
                let key = live_button(&runner, "Select Home");
                let label = Chord::parse(chord).unwrap().label();
                assert_eq!(
                    runner.state().client_shortcut_labels(),
                    [("switch-home".into(), label.clone())]
                );
                assert!(
                    runner
                        .accessibility_json()
                        .to_string()
                        .contains(&format!(r#""shortcut":"{label}""#))
                );
                match input {
                    SourceOfTest::Pointer => runner.click(&key).unwrap(),
                    SourceOfTest::Keyboard if chord == "f8" => {
                        runner.send_key(key_event(8))
                    }
                    SourceOfTest::Keyboard => runner.send_key(press(
                        'J',
                        KeyPlatform::current() == KeyPlatform::Mac,
                    )),
                    SourceOfTest::Accessibility => {
                        assert!(runner.accessibility_action(
                            &key,
                            rune::accesskit::Action::Click,
                            None
                        ));
                    }
                }
                let selected = runner.state().with_workspace(|workspace| {
                    (
                        workspace.owner,
                        workspace.route().clone(),
                        workspace.back_stack().cloned().collect::<Vec<_>>(),
                    )
                });
                assert_eq!(
                    selected.0.to_string(),
                    "agent-0199b283-f06a-722b-8c75-476700ee1002"
                );
                assert!(runner.state_mut().take_workspace_events().is_empty());
                results.push(selected);
            }
            assert_eq!(results[0], results[1]);
            assert_eq!(results[0], results[2]);
        }
    }

    enum SourceOfTest {
        Pointer,
        Keyboard,
        Accessibility,
    }

    fn key_event(function: u8) -> KeyEvent {
        KeyEvent {
            key: Key::Function(function),
            mods: Mods::default(),
        }
    }

    fn key_eight(runner: &mut RuneScreenRunner, pressed: bool, repeat: bool) {
        runner.send_physical_key(
            rune::PhysicalInput::Key {
                key: rune::PhysicalKeyCode::F8,
                mods: Mods::default(),
                pressed,
                repeat,
                text: None,
                consumed_mods: Mods::default(),
            },
            key_event(8),
        );
    }

    #[test]
    fn client_shortcut_sdk_hidden_controls_repeat_and_native_inputs_cannot_dispatch()
     {
        let mut roots = Catalog::default();
        let src = r#"
local items = { h.ui.button("Open Conversations", nav.go({route="conversations"}), "history") }
if children.composer ~= nil then
    table.insert(items, children.composer)
end
return h.ui.stack(items)
"#;
        let spec = r#"{ { chord = "f8", control = "history" }, { chord = "j", control = "history" } }"#;
        let first = install(&mut roots, "first", spec, src);
        let second = install(&mut roots, "second", spec, src);
        let hidden =
            install(&mut roots, "hidden", spec, "return h.ui.stack({})");
        let disabled = install(
            &mut roots,
            "disabled",
            spec,
            r#"return h.ui.button("Private workspace", nav.owner("agent-0199b283-f06a-722b-8c75-476700ee9222"), "history")"#,
        );
        let mut run = RuneScreenRunner::with_root(
            window_state(),
            (1440.0, 900.0),
            &roots,
            &first,
        )
        .unwrap();
        key_eight(&mut run, true, false);
        assert_eq!(
            run.state().route(),
            heiko_ui_state::route::Route::Conversations
        );
        run.open(heiko_ui_state::route::Route::NewRun);
        run.choose_root(&roots, &second).unwrap();
        key_eight(&mut run, true, true);
        assert_eq!(run.state().route(), heiko_ui_state::route::Route::NewRun);
        key_eight(&mut run, false, false);
        key_eight(&mut run, true, false);
        assert_eq!(
            run.state().route(),
            heiko_ui_state::route::Route::Conversations
        );
        key_eight(&mut run, false, false);

        run.open(heiko_ui_state::route::Route::NewRun);
        run.choose_root(&roots, &hidden).unwrap();
        assert!(run.state().client_shortcut_labels().is_empty());
        run.send_key(key_event(8));
        assert_eq!(run.state().route(), heiko_ui_state::route::Route::NewRun);
        run.choose_root(&roots, &disabled).unwrap();
        run.send_key(key_event(8));
        assert_eq!(run.state().route(), heiko_ui_state::route::Route::NewRun);
        assert_eq!(
            run.state().active_owner(),
            heiko_ui_plugin::OwnerId::Personal
        );

        run.choose_root(&roots, &second).unwrap();
        run.click("composer-input").unwrap();
        run.ime(rune::Ime::Preedit("に".into(), Some((3, 3)), Vec::new()));
        run.send_key(key(Key::Text("j".into())));
        run.ime(rune::Ime::Commit("日本".into()));
        assert_eq!(run.state().route(), heiko_ui_state::route::Route::NewRun);
        assert!(run.state().composer_text().contains("日本"));
        run.state_mut().apply(ShellAction::OpenSearch);
        run.invalidate();
        run.settle();
        run.send_key(key_event(8));
        assert!(run.state().overlay.is_search());
        run.send_key(key(Key::Escape));
        assert!(!run.state().overlay.is_search());
        assert_eq!(run.state().route(), heiko_ui_state::route::Route::NewRun);
    }

    #[test]
    fn client_shortcut_sdk_rejects_duplicate_reserved_and_ambiguous_declarations()
     {
        let mut roots = Catalog::default();
        let content = r#"return h.ui.button("Open Conversations", nav.go({route="conversations"}), "target")"#;
        for (name, spec, reason) in [
            (
                "duplicate",
                r#"{ { chord="f8",control="target" }, { chord="F8",control="other" } }"#,
                "duplicate shortcut",
            ),
            (
                "dismiss",
                r#"{ { chord="Escape",control="target" } }"#,
                "reserved",
            ),
            (
                "back",
                r#"{ { chord="alt+left",control="target" } }"#,
                "reserved",
            ),
            (
                "invalid",
                r#"{ { chord="bork+zz",control="target" } }"#,
                "invalid key chord",
            ),
        ] {
            let invalid = install(&mut roots, name, spec, content);
            let mut state = window_state();
            let error = state.choose_root(&roots, &invalid).unwrap_err();
            assert!(
                matches!(error, super::super::root::Error::Invalid { message, .. } if message.contains(reason))
            );
            assert_eq!(state.selected_root(), Choice::Bundled);
            assert!(state.take_workspace_events().is_empty());
        }
        let mut frame = heiko_ui_client_luau::root::Root::load(
            heiko_ui_client_luau::Program::v1(
                PackageId::new("sample"),
                [(
                    "client".into(),
                    format!(
                        r#"local h = require("heiko")
return h.ui.root {{ id="layout", render=function(_, nav) {content} end }}"#
                    ),
                )]
                .into(),
            ),
            "client".into(),
        )
        .unwrap()
        .render(&serde_json::json!({}))
        .unwrap();
        use heiko_ui_client::{RecordId, activation::Effect};
        frame.targets.insert(
            LocalControl {
                entity: Some(RecordId::new("child")),
                key: NodeKey("target".into()),
            },
            Effect::Back,
        );
        let specs = Specification::parse(&[Shortcut {
            chord: "f8".into(),
            control: NodeKey("target".into()),
        }])
        .unwrap();
        assert!(
            Specification::select(&specs, &frame)
                .err()
                .unwrap()
                .contains("ambiguous control")
        );
    }

    #[test]
    fn client_shortcut_priority_preserves_default_bindings_and_event_counts() {
        let mut catalog = Catalog::default();
        let root = install(
            &mut catalog,
            "defaults",
            "{}",
            r#"
return h.ui.stack({
    h.ui.button("Search", { kind = "sidebar_open", row = "btn-search" }, "btn-search"),
    h.ui.button("New run", nav.go({ route = "new_run" }), "nav-new-run"),
})
"#,
        );
        for cmd in [false, true] {
            let mut by_key = RuneScreenRunner::with_root(
                RuneShellState::sample(),
                (1440.0, 900.0),
                &catalog,
                &root,
            )
            .unwrap();
            let mut by_click = RuneScreenRunner::with_root(
                RuneShellState::sample(),
                (1440.0, 900.0),
                &catalog,
                &root,
            )
            .unwrap();
            let search = live_button(&by_click, "Search");
            by_key.send_key(press('K', cmd));
            by_click.click(&search).unwrap();
            assert!(by_key.state().overlay.is_search());
            assert_eq!(
                by_key.state_mut().take_events(),
                by_click.state_mut().take_events()
            );
            by_key.send_key(key(Key::Escape));
            assert!(!by_key.state().overlay.is_search());
            by_key.open(heiko_ui_state::route::Route::Conversations);
            by_click.open(heiko_ui_state::route::Route::Conversations);
            by_click.send_key(key(Key::Escape));
            let new_run = live_button(&by_click, "New run");
            by_key.send_key(press('N', cmd));
            by_click.click(&new_run).unwrap();
            assert_eq!(
                by_key.state().route_debug(),
                by_click.state().route_debug()
            );
            assert_eq!(
                by_key.state_mut().take_workspace_events(),
                by_click.state_mut().take_workspace_events()
            );
            by_key.send_key(KeyEvent {
                key: Key::Left,
                mods: Mods {
                    alt: true,
                    ..Mods::default()
                },
            });
            assert_eq!(
                by_key.state().route(),
                heiko_ui_state::route::Route::Conversations
            );
            assert!(by_key.state().overlay == ShellOverlay::None);
            assert!(!handle(by_key.state_mut(), &key(Key::Right), None));
        }
    }

    #[test]
    fn client_shortcut_priority_native_text_and_topmost_overlay_precede_root() {
        let mut catalog = Catalog::default();
        let root = install(
            &mut catalog,
            "keys",
            r#"{ { chord = "x", control = "history" } }"#,
            r#"
local items = { h.ui.button("Open Conversations", nav.go({route="conversations"}), "history") }
if children.composer ~= nil then
    table.insert(items, children.composer)
end
return h.ui.stack(items)
"#,
        );
        let mut window = RuneScreenRunner::with_root(
            window_state(),
            (1440.0, 900.0),
            &catalog,
            &root,
        )
        .unwrap();
        window.open(heiko_ui_state::route::Route::NewRun);
        window.click("composer-input").unwrap();
        window.send_key(key(Key::Text("x".to_owned())));
        window.ime(rune::Ime::Commit("日本".into()));
        assert_eq!(window.state().composer_text(), "x日本");
        assert_eq!(
            window.state().route(),
            heiko_ui_state::route::Route::NewRun
        );

        window
            .state_mut()
            .composer_popover
            .toggle(ComposerPopover::Model);
        window.state_mut().apply(ShellAction::OpenSearch);
        window.invalidate();
        window.settle();
        window.send_key(key(Key::Escape));
        assert!(!window.state().overlay.is_search());
        assert!(window.state().composer_popover.is_open());
        window.send_key(key(Key::Escape));
        assert!(!window.state().composer_popover.is_open());
        assert_eq!(
            window.state().route(),
            heiko_ui_state::route::Route::NewRun
        );
        assert!(window.elements().iter().any(|el| el.key.as_deref()
            == Some("composer-input")
            && el.focused));

        window.open(heiko_ui_state::route::Route::More);
        window.send_key(key(Key::Text("x".to_owned())));
        assert_eq!(
            window.state().route(),
            heiko_ui_state::route::Route::Conversations
        );
    }

    #[test]
    fn new_run_autofocuses_composer_and_tab_reaches_it_when_unfocused() {
        let mut state = RuneShellState::sample();
        state
            .install_embedded_luau_root(
                crate::shell::root::embedded_client_modules(),
            )
            .expect("install default root");
        state.navigate_workspace(heiko_ui_state::route::Route::Models);
        let mut window = RuneScreenRunner::new(state, (1440.0, 900.0));

        let composer_focused = |w: &RuneScreenRunner| {
            w.elements().iter().any(|el| {
                !el.exiting
                    && el.key.as_deref() == Some("composer-input")
                    && el.focused
            })
        };

        // 1. Ctrl+N from another route navigates to NewRun and focuses composer.
        window.send_key(KeyEvent {
            key: Key::Text("n".to_owned()),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        });
        assert_eq!(
            window.state().route(),
            heiko_ui_state::route::Route::NewRun
        );
        assert!(
            composer_focused(&window),
            "Ctrl+N must auto-focus composer-input"
        );
        window.send_key(key(Key::Text("a".to_owned())));
        assert_eq!(window.state().composer_text(), "a");

        // 2. Tabbing away and cycling Tab reaches composer-input again.
        window.send_key(key(Key::Tab));
        assert!(
            !composer_focused(&window),
            "Tab should move focus off composer-input"
        );
        let mut reached = false;
        for _ in 0..40 {
            window.send_key(key(Key::Tab));
            if composer_focused(&window) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab must be able to reach composer-input");

        // 3. Ctrl+K -> "New run" from another route focuses composer-input.
        window.open(heiko_ui_state::route::Route::Models);
        window.send_key(KeyEvent {
            key: Key::Text("k".to_owned()),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        });
        assert!(window.state().overlay.is_search());
        for ch in "New run".chars() {
            window.send_key(key(Key::Text(ch.to_string())));
        }
        window.send_key(key(Key::Enter));
        assert_eq!(
            window.state().route(),
            heiko_ui_state::route::Route::NewRun
        );
        assert!(
            composer_focused(&window),
            "Ctrl+K -> New run must auto-focus composer-input"
        );
    }

    #[test]
    fn ctrl_n_and_search_new_run_stay_in_active_agent_and_focus_team_message() {
        use heiko_ui_plugin::agents::{AgentId, NAME};
        use heiko_ui_state::{
            catalog::{Catalog as HostCatalog, OwnerCatalog},
            route::Route,
            update::HostUpdate,
        };

        heiko_ui_state::plugins::install_if_unset(|| {
            heiko_ui_plugin::Registry::new().with(heiko_agents::AgentsUi)
        });

        let ceo: AgentId =
            "0199b283-f06a-722b-8c75-476700ee10aa".parse().unwrap();
        let ceo_owner = ceo.scope();
        let mut catalog = HostCatalog {
            owners: Some(OwnerCatalog::new([
                (heiko_ui_plugin::OwnerId::Personal, "Personal"),
                (ceo_owner, "ceo"),
            ])),
            ..HostCatalog::default()
        };
        catalog.plugin_data.insert(
            NAME.into(),
            serde_json::json!({
                "agents": [{
                    "id": ceo,
                    "name": "ceo",
                    "purpose": "Coordinate team work",
                    "status": { "state": "waiting" },
                    "triggers": [],
                    "used_today": 0,
                    "grant": { "since": 0, "tokens": 0 },
                    "queued": 0,
                    "notices": []
                }]
            })
            .into(),
        );

        let mut state = RuneShellState::new_workspace(1440.0);
        state
            .install_embedded_luau_root(
                crate::shell::root::embedded_client_modules(),
            )
            .expect("install default root");
        state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
        assert_eq!(state.active_owner(), ceo_owner);
        state.navigate_workspace(Route::Models);
        let mut window = RuneScreenRunner::new(state, (1440.0, 900.0));

        let team_message_focused = |w: &RuneScreenRunner| {
            w.elements().iter().any(|el| {
                !el.exiting
                    && el.key.as_deref() == Some("team-message")
                    && el.focused
            })
        };

        // 1. Ctrl+N on an agent stays in that agent, navigates to inbox, and
        // focuses team-message instead of jumping to hidden Personal NewRun.
        window.send_key(press('n', false));
        assert_eq!(window.state().active_owner(), ceo_owner);
        assert_eq!(window.state().route(), Route::inbox());
        assert!(
            team_message_focused(&window),
            "Ctrl+N on an agent must focus team-message on desktop"
        );

        // 2. Ctrl+K -> "New run" on an agent does the same.
        window.open(Route::Models);
        window.send_key(press('k', false));
        assert!(window.state().overlay.is_search());
        for ch in "New run".chars() {
            window.send_key(key(Key::Text(ch.to_string())));
        }
        window.send_key(key(Key::Enter));
        assert_eq!(window.state().active_owner(), ceo_owner);
        assert_eq!(window.state().route(), Route::inbox());
        assert!(
            team_message_focused(&window),
            "Ctrl+K -> New run on an agent must focus team-message on desktop"
        );

        // 3. Switching explicitly to Personal preserves NewRun + composer-input.
        window
            .state_mut()
            .select_owner(heiko_ui_plugin::OwnerId::Personal);
        window.open(Route::Models);
        window.send_key(press('n', false));
        assert_eq!(
            window.state().active_owner(),
            heiko_ui_plugin::OwnerId::Personal
        );
        assert_eq!(window.state().route(), Route::NewRun);
        assert!(window.elements().iter().any(|el| {
            !el.exiting
                && el.key.as_deref() == Some("composer-input")
                && el.focused
        }));
    }
}
