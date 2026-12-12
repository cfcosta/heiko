//! Ordered handling of keys that Rune's native controls pass to the window.

use rune::{Key, KeyEvent};

use super::root::ActiveRoot;
use crate::{
    machines::ShellOverlay,
    state::{RuneShellState, ShellAction, ShellRoute},
};

pub(super) fn handle(state: &mut RuneShellState, event: &KeyEvent) -> bool {
    let overlay = has_overlay(state);
    if overlay && matches!(event.key, Key::Escape) {
        state.apply(ShellAction::DismissTopOverlay);
        return true;
    }

    if reserved(event) {
        return false;
    }
    let root = match (&state.window_root, overlay) {
        (
            ActiveRoot::Installed {
                shortcuts: Some(shortcuts),
                ..
            },
            false,
        ) => shortcuts(event),
        _ => None,
    };
    let Some(action) = root.or_else(|| bundled(event)) else {
        return false;
    };
    state.apply(action);
    true
}

pub(super) fn has_overlay(state: &RuneShellState) -> bool {
    state.overlay != ShellOverlay::None
        || state.composer_popover.is_open()
        || !state.slash_suggestions().is_empty()
        || !state.transient_plugin_ui.is_empty()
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
        Some(ShellAction::Navigate(ShellRoute::NewRun))
    } else if matches!(event.key, Key::Left) && event.mods.alt {
        Some(ShellAction::GoBack)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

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
        shell::{
            legacy_contents,
            root::{Catalog, Choice},
        },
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

    #[test]
    fn client_shortcut_priority_preserves_default_bindings_and_event_counts() {
        for cmd in [false, true] {
            let mut by_key = RuneScreenRunner::sample((1440.0, 900.0));
            let mut by_click = RuneScreenRunner::sample((1440.0, 900.0));
            by_key.send_key(press('K', cmd));
            by_click.click("btn-search").unwrap();
            assert!(by_key.state().overlay.is_search());
            assert_eq!(
                by_key.state_mut().take_events(),
                by_click.state_mut().take_events()
            );
            by_key.send_key(key(Key::Escape));
            assert!(!by_key.state().overlay.is_search());
            by_key.open(ShellRoute::History);
            by_click.open(ShellRoute::History);
            by_click.send_key(key(Key::Escape));
            by_key.send_key(press('N', cmd));
            by_click.click("nav-new-run").unwrap();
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
            assert_eq!(by_key.state().route, ShellRoute::History);
            assert!(by_key.state().overlay == ShellOverlay::None);
            assert!(!handle(by_key.state_mut(), &key(Key::Right)));
        }
    }

    #[test]
    fn client_shortcut_priority_native_text_and_topmost_overlay_precede_root() {
        let root = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("keys"),
            contribution: ContributionId::new("layout"),
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let mut catalog = Catalog::default();
        catalog
            .register_with_shortcuts(
                root.clone(),
                Ok(Arc::new(legacy_contents)),
                Some(Arc::new(move |event| {
                    if matches!(&event.key, Key::Escape | Key::Text(_)) {
                        seen.fetch_add(1, Ordering::Relaxed);
                        Some(ShellAction::Navigate(ShellRoute::History))
                    } else {
                        None
                    }
                })),
            )
            .unwrap();
        let mut window = RuneScreenRunner::with_root(
            RuneShellState::sample(),
            (1440.0, 900.0),
            &catalog,
            &Choice::Installed(root),
        )
        .unwrap();
        window.open(ShellRoute::NewRun);
        window.click("composer-input").unwrap();
        window.send_key(key(Key::Text("x".to_owned())));
        window.ime(rune::Ime::Commit("日本".into()));
        assert_eq!(window.state().composer_text(), "x日本");
        assert_eq!(calls.load(Ordering::Relaxed), 0);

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
        assert_eq!(window.state().route, ShellRoute::NewRun);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert!(window.elements().iter().any(|el| el.key.as_deref()
            == Some("composer-input")
            && el.focused));

        assert!(handle(window.state_mut(), &key(Key::Escape)));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(window.state().route, ShellRoute::History);
    }
}
