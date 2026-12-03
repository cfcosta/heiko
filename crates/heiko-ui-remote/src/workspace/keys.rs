//! Global and live plugin-declared keybindings for [`Workspace`](super::Workspace) (ADR 0068).

use gpui::{App, KeyBinding};

use super::{
    GoBack,
    NewRun,
    OpenItem,
    Search,
    ShowHistory,
    ShowPlugins,
    ShowRuns,
    SlashComplete,
    SlashDown,
    SlashUp,
    Workspace,
    ZoomIn,
    ZoomOut,
    ZoomReset,
};

/// One plugin keybinding after validation, reserved-key filtering, and
/// deterministic conflict resolution (ADR 0068).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPluginKey {
    pub keystroke: gpui::Keystroke,
    pub plugin: &'static str,
    pub key: String,
}

pub(super) const CONTEXT: &str = "Workspace";

/// Binds the workspace's own core keys. Plugin keys (both static
/// `Manifest::key` and dynamic `Manifest::listed_keys`) are resolved
/// live per workspace via [`resolve_plugin_keys`] so newly activated,
/// forked, or disabled Luau plugins take effect immediately (ADR 0068).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(own_keys());
}

/// Whether two keystrokes represent the same physical shortcut (key +
/// modifiers, ignoring platform-dependent `key_char`).
fn same_keystroke(a: &gpui::Keystroke, b: &gpui::Keystroke) -> bool {
    a.key == b.key && a.modifiers == b.modifiers
}

/// Whether `stroke` is eligible as a global plugin shortcut: it must
/// carry a non-shift shortcut modifier (`control`, `alt`, `platform`, or
/// `function`) or be a function key (`f1`–`f20`), so plugins can never
/// hijack plain typing keys.
fn is_shortcut_stroke(stroke: &gpui::Keystroke) -> bool {
    let m = stroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return true;
    }
    stroke
        .key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=20).contains(&n))
}

/// All keystrokes reserved by heiko's workspace navigation, text
/// editing (`TextInput`), and terminal views. No plugin may shadow any
/// of these strokes (ADR 0068).
pub fn reserved_keystrokes() -> Vec<gpui::Keystroke> {
    let mut strokes: Vec<gpui::Keystroke> = own_keys()
        .into_iter()
        .flat_map(|b| {
            b.keystrokes()
                .iter()
                .map(|ks| ks.inner().clone())
                .collect::<Vec<_>>()
        })
        .collect();
    for spec in [
        "backspace",
        "delete",
        "left",
        "right",
        "shift-left",
        "shift-right",
        "home",
        "end",
        "enter",
        "shift-enter",
        "secondary-a",
        "secondary-c",
        "secondary-v",
        "secondary-x",
        "secondary-z",
        "ctrl-a",
        "ctrl-c",
        "ctrl-v",
        "ctrl-x",
        "ctrl-z",
        "ctrl-shift-c",
        "ctrl-shift-z",
    ] {
        if let Ok(stroke) = gpui::Keystroke::parse(spec) {
            strokes.push(stroke);
        }
    }
    strokes
}

/// Resolves plugin key declarations in registry/plugin order:
/// - Drops empty, multi-stroke, or unparseable specs.
/// - Drops bare typing keys without a shortcut modifier.
/// - Drops any keystroke colliding with `reserved`.
/// - First valid declarer wins deterministically on conflict.
pub fn resolve_plugin_keys(
    reserved: &[gpui::Keystroke],
    declarations: &[(&'static str, Vec<String>)],
) -> Vec<ResolvedPluginKey> {
    let mut bound: Vec<ResolvedPluginKey> = Vec::new();
    for (plugin, keys) in declarations {
        for raw in keys {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.split_whitespace().count() != 1 {
                continue;
            }
            let Ok(stroke) = gpui::Keystroke::parse(trimmed) else {
                continue;
            };
            if !is_shortcut_stroke(&stroke) {
                continue;
            }
            if reserved.iter().any(|r| same_keystroke(r, &stroke)) {
                continue;
            }
            if bound
                .iter()
                .any(|other| same_keystroke(&other.keystroke, &stroke))
            {
                continue;
            }
            bound.push(ResolvedPluginKey {
                keystroke: stroke,
                plugin,
                key: raw.clone(),
            });
        }
    }
    bound
}

/// The workspace's own keys.
fn own_keys() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("escape", GoBack, Some(CONTEXT)),
        KeyBinding::new("alt-left", GoBack, Some(CONTEXT)),
        KeyBinding::new("ctrl-n", NewRun, Some(CONTEXT)),
        KeyBinding::new("ctrl-1", ShowRuns, Some(CONTEXT)),
        KeyBinding::new("ctrl-3", ShowHistory, Some(CONTEXT)),
        KeyBinding::new("ctrl-4", ShowPlugins, Some(CONTEXT)),
        KeyBinding::new("ctrl-k", Search, Some(CONTEXT)),
        // The interface's size, as a browser zooms a page.
        KeyBinding::new("ctrl-=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("ctrl-+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("ctrl--", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("ctrl-0", ZoomReset, Some(CONTEXT)),
        // The composer's popover; elsewhere the keys go on.
        KeyBinding::new("up", SlashUp, Some(CONTEXT)),
        KeyBinding::new("down", SlashDown, Some(CONTEXT)),
        KeyBinding::new("tab", SlashComplete, Some(CONTEXT)),
        // The inbox: Enter opens the selected item in full.
        KeyBinding::new("enter", OpenItem, Some(CONTEXT)),
    ]
}

impl Workspace {
    /// Rebuilds the live conflict-resolved plugin keybindings from the
    /// plugin registry's static keys and each plugin's current catalog data.
    pub(crate) fn rebuild_plugin_keys(&mut self) {
        if self.draws_remote_views() {
            self.plugin_keys.clear();
            return;
        }
        let unset = heiko_ui_plugin::PluginValue::default();
        let declarations: Vec<(&'static str, Vec<String>)> =
            crate::plugins::registry()
                .plugins()
                .map(|plugin| {
                    let mut keys: Vec<String> =
                        plugin.keys().into_iter().map(str::to_owned).collect();
                    let data = self
                        .catalog
                        .plugin_data
                        .get(plugin.name())
                        .unwrap_or(&unset);
                    for listed in plugin.listed_keys(data) {
                        if !keys.contains(&listed) {
                            keys.push(listed);
                        }
                    }
                    (plugin.name(), keys)
                })
                .collect();
        self.plugin_keys =
            resolve_plugin_keys(&reserved_keystrokes(), &declarations);
    }

    /// Returns the resolved plugin key matching `stroke`, if any.
    pub(crate) fn match_plugin_key(
        &self,
        stroke: &gpui::Keystroke,
    ) -> Option<&ResolvedPluginKey> {
        self.plugin_keys
            .iter()
            .find(|bound| same_keystroke(&bound.keystroke, stroke))
    }
}
