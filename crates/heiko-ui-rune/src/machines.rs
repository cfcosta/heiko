//! Explicit UI-layer state machines for `heiko-ui-rune`.
//!
//! Keeps mutually exclusive UI chrome states (`ComposerPopover`, `ShellOverlay`)
//! and bidirectional `TextEdit` ↔ `HeadlessWorkspace` field synchronization
//! (`SyncedEdit`) representable only in valid states.

use rune::TextEdit;
use serde::{Deserialize, Serialize};

/// Mutually exclusive inline popover anchored above the prompt composer.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ComposerPopover {
    #[default]
    Closed,
    Model,
    Effort,
    Issue,
    Mention,
}

impl ComposerPopover {
    pub const fn is_open(self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub const fn is(self, kind: Self) -> bool {
        matches!(
            (self, kind),
            (Self::Closed, Self::Closed)
                | (Self::Model, Self::Model)
                | (Self::Effort, Self::Effort)
                | (Self::Issue, Self::Issue)
                | (Self::Mention, Self::Mention)
        )
    }

    /// Toggles `target`: closes if already showing `target`, otherwise switches
    /// exclusively to `target`.
    pub fn toggle(&mut self, target: Self) {
        if *self == target {
            *self = Self::Closed;
        } else {
            *self = target;
        }
    }

    /// Closes any open popover, returning `true` if one was open.
    pub fn close(&mut self) -> bool {
        if self.is_open() {
            *self = Self::Closed;
            true
        } else {
            false
        }
    }
}

/// Mutually exclusive full-shell overlay (`Search` palette or mobile `PhoneDrawer`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ShellOverlay {
    #[default]
    None,
    Search,
    PhoneDrawer,
}

impl ShellOverlay {
    pub const fn is_search(self) -> bool {
        matches!(self, Self::Search)
    }

    pub const fn is_phone_drawer(self) -> bool {
        matches!(self, Self::PhoneDrawer)
    }

    pub fn open_search(&mut self) -> bool {
        if *self != Self::Search {
            *self = Self::Search;
            true
        } else {
            false
        }
    }

    pub fn close_search(&mut self) -> bool {
        if *self == Self::Search {
            *self = Self::None;
            true
        } else {
            false
        }
    }

    pub fn toggle_search(&mut self) -> bool {
        if *self == Self::Search {
            *self = Self::None;
            false
        } else {
            *self = Self::Search;
            true
        }
    }

    /// Toggles the phone drawer when in phone layout; closes it otherwise.
    /// Returns `Some(open)` if the drawer state changed.
    pub fn toggle_phone_drawer(&mut self, is_phone: bool) -> Option<bool> {
        if is_phone {
            if *self == Self::PhoneDrawer {
                *self = Self::None;
                Some(false)
            } else {
                *self = Self::PhoneDrawer;
                Some(true)
            }
        } else if *self == Self::PhoneDrawer {
            *self = Self::None;
            Some(false)
        } else {
            None
        }
    }

    pub fn close_phone_drawer(&mut self) -> bool {
        if *self == Self::PhoneDrawer {
            *self = Self::None;
            true
        } else {
            false
        }
    }

    /// Auto-closes the phone drawer when resizing out of phone layout.
    pub fn on_resize(&mut self, is_phone: bool) -> bool {
        if !is_phone && *self == Self::PhoneDrawer {
            *self = Self::None;
            true
        } else {
            false
        }
    }

    /// Dismisses whichever overlay is active, returning the dismissed variant.
    pub fn dismiss(&mut self) -> Option<Self> {
        match *self {
            Self::None => None,
            active => {
                *self = Self::None;
                Some(active)
            }
        }
    }
}

/// A Rune [`TextEdit`] paired with its last workspace-synced value so local
/// typing is never clobbered when `HeadlessWorkspace` re-projects state.
#[derive(Debug, Clone, Default)]
pub struct SyncedEdit {
    pub edit: TextEdit,
    last_synced: String,
}

impl SyncedEdit {
    pub fn text(&self) -> &str {
        &self.edit.text
    }

    /// Pushes unsynced local edits into `HeadlessWorkspace` before a workspace
    /// mutation runs.
    pub fn push_to_workspace(&mut self, write: impl FnOnce(String)) {
        if self.edit.text != self.last_synced {
            let next = self.edit.text.clone();
            write(next.clone());
            self.last_synced = next;
        }
    }

    /// Pulls a workspace-side change into the local `TextEdit` only when the
    /// workspace value actually diverged from `last_synced`.
    pub fn pull_from_workspace(&mut self, ws_value: String) {
        if ws_value != self.last_synced {
            self.edit = TextEdit::new(ws_value.clone());
            self.last_synced = ws_value;
        }
    }

    /// Sets both the local `TextEdit` and `last_synced` cleanly.
    pub fn set(&mut self, value: impl Into<String>) {
        let value = value.into();
        self.edit = TextEdit::new(value.clone());
        self.last_synced = value;
    }

    /// Clears both the local `TextEdit` and `last_synced`.
    pub fn clear(&mut self) {
        self.edit.clear();
        self.last_synced.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_popover_is_mutually_exclusive_and_toggles_cleanly() {
        let mut p = ComposerPopover::default();
        assert!(!p.is_open());

        p.toggle(ComposerPopover::Model);
        assert_eq!(p, ComposerPopover::Model);
        assert!(p.is_open());

        // Switching to Effort closes Model automatically.
        p.toggle(ComposerPopover::Effort);
        assert_eq!(p, ComposerPopover::Effort);

        // Toggling the active variant closes it.
        p.toggle(ComposerPopover::Effort);
        assert_eq!(p, ComposerPopover::Closed);
        assert!(!p.close());
    }

    #[test]
    fn shell_overlay_enforces_exclusivity_and_closes_drawer_on_desktop_resize()
    {
        let mut o = ShellOverlay::default();
        assert_eq!(o.toggle_phone_drawer(true), Some(true));
        assert!(o.is_phone_drawer());

        // Opening Search replaces PhoneDrawer cleanly.
        assert!(o.open_search());
        assert!(o.is_search());
        assert!(!o.is_phone_drawer());

        // Dismiss returns the active overlay.
        assert_eq!(o.dismiss(), Some(ShellOverlay::Search));
        assert_eq!(o.dismiss(), None);

        // Resizing to desktop closes PhoneDrawer automatically.
        assert_eq!(o.toggle_phone_drawer(true), Some(true));
        assert!(o.on_resize(false));
        assert_eq!(o, ShellOverlay::None);
    }

    #[test]
    fn synced_edit_preserves_local_typing_and_accepts_workspace_updates() {
        let mut field = SyncedEdit::default();
        let mut ws_value = String::new();

        // User types locally.
        field.edit = TextEdit::new("acme-app");
        // Before workspace mutation, push local edit to workspace.
        field.push_to_workspace(|v| ws_value = v);
        assert_eq!(ws_value, "acme-app");

        // Re-projecting the same workspace value is a no-op.
        field.pull_from_workspace(ws_value.clone());
        assert_eq!(field.text(), "acme-app");

        // A genuine workspace-side reset updates the local edit.
        field.pull_from_workspace("renamed-app".to_owned());
        assert_eq!(field.text(), "renamed-app");
    }
}
