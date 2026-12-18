//! Explicit UI-layer state machines for `heiko-ui-rune`.
//!
//! Keeps mutually exclusive UI chrome states (`ComposerPopover`, `ShellOverlay`)
//! and bidirectional `TextEdit` ↔ `HeadlessWorkspace` field synchronization
//! (`SyncedEdit`) representable only in valid states.

use std::collections::HashMap;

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
    Speed,
    Issue,
    Mention,
    Slash,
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
                | (Self::Speed, Self::Speed)
                | (Self::Issue, Self::Issue)
                | (Self::Mention, Self::Mention)
                | (Self::Slash, Self::Slash)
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

/// Mutually exclusive full-shell overlay (`Search` palette, mobile
/// `PhoneDrawer`, or narrow/phone `Inspector` details drawer).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ShellOverlay {
    #[default]
    None,
    Search,
    PhoneDrawer,
    Inspector,
}

impl ShellOverlay {
    pub const fn is_search(self) -> bool {
        matches!(self, Self::Search)
    }

    pub const fn is_phone_drawer(self) -> bool {
        matches!(self, Self::PhoneDrawer)
    }

    pub const fn is_inspector(self) -> bool {
        matches!(self, Self::Inspector)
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

    pub fn toggle_inspector(&mut self) -> bool {
        if *self == Self::Inspector {
            *self = Self::None;
            false
        } else {
            *self = Self::Inspector;
            true
        }
    }

    pub fn close_inspector(&mut self) -> bool {
        if *self == Self::Inspector {
            *self = Self::None;
            true
        } else {
            false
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

/// Stable keys for workspace-synchronized [`SyncedEdit`] buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyncedField {
    SetupProjectName,
    SetupRepoFilter,
    SetupFirstTask,
    WorkspaceCommitTitle,
    PairAddress,
}

/// Stable string keys for well-known local (non-CRDT) [`TextEdit`] buffers.
pub mod local_field {
    pub const PAIR_CODE: &str = "pair:code";
    pub const SEARCH: &str = "search";
}

/// Unified keyed store for Rune [`SyncedEdit`] and local [`TextEdit`] buffers.
#[derive(Debug, Clone)]
pub struct EditBuffers {
    synced: HashMap<SyncedField, SyncedEdit>,
    local: HashMap<String, TextEdit>,
}

impl Default for EditBuffers {
    fn default() -> Self {
        let mut synced = HashMap::with_capacity(5);
        for key in [
            SyncedField::SetupProjectName,
            SyncedField::SetupRepoFilter,
            SyncedField::SetupFirstTask,
            SyncedField::WorkspaceCommitTitle,
            SyncedField::PairAddress,
        ] {
            synced.insert(key, SyncedEdit::default());
        }
        let mut local = HashMap::with_capacity(2);
        local.insert(
            local_field::PAIR_CODE.to_owned(),
            TextEdit::new("").secure(),
        );
        local.insert(local_field::SEARCH.to_owned(), TextEdit::default());
        Self { synced, local }
    }
}

impl EditBuffers {
    pub fn synced(&self, key: SyncedField) -> &SyncedEdit {
        self.synced.get(&key).expect("known synced field")
    }

    pub fn synced_mut(&mut self, key: SyncedField) -> &mut SyncedEdit {
        self.synced.entry(key).or_default()
    }

    pub fn local(&self, key: &str) -> &TextEdit {
        self.local.get(key).expect("known local field")
    }

    pub fn local_get(&self, key: &str) -> Option<&TextEdit> {
        self.local.get(key)
    }

    pub fn local_get_mut(&mut self, key: &str) -> Option<&mut TextEdit> {
        self.local.get_mut(key)
    }

    pub fn local_mut(&mut self, key: impl Into<String>) -> &mut TextEdit {
        self.local.entry(key.into()).or_default()
    }

    pub fn local_clear(&mut self, key: &str) {
        if let Some(edit) = self.local.get_mut(key) {
            edit.clear();
        }
    }

    pub fn local_insert(&mut self, key: impl Into<String>, edit: TextEdit) {
        self.local.insert(key.into(), edit);
    }

    pub fn local_retain(
        &mut self,
        mut f: impl FnMut(&String, &mut TextEdit) -> bool,
    ) {
        self.local.retain(|k, v| {
            k == local_field::PAIR_CODE || k == local_field::SEARCH || f(k, v)
        });
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    hegel::pretty_print_as_debug!(ComposerPopover);

    struct UiMachinesModel {
        popover: ComposerPopover,
        overlay: ShellOverlay,
        is_phone: bool,
        synced: SyncedEdit,
        ws_field: String,
        local_dirty: bool,
    }

    impl UiMachinesModel {
        fn new() -> Self {
            Self {
                popover: ComposerPopover::Closed,
                overlay: ShellOverlay::None,
                is_phone: false,
                synced: SyncedEdit::default(),
                ws_field: String::new(),
                local_dirty: false,
            }
        }
    }

    #[hegel::state_machine]
    impl UiMachinesModel {
        #[rule]
        fn toggle_popover(&mut self, tc: TestCase) {
            let target = tc.draw(gs::sampled_from(vec![
                ComposerPopover::Model,
                ComposerPopover::Effort,
                ComposerPopover::Speed,
                ComposerPopover::Issue,
                ComposerPopover::Mention,
                ComposerPopover::Slash,
            ]));
            let was = self.popover;
            self.popover.toggle(target);
            if was == target {
                assert_eq!(self.popover, ComposerPopover::Closed);
            } else {
                assert_eq!(self.popover, target);
            }
        }

        #[rule]
        fn toggle_search(&mut self, _tc: TestCase) {
            let was_search = self.overlay.is_search();
            let now_search = self.overlay.toggle_search();
            assert_eq!(now_search, !was_search);
            assert_eq!(self.overlay.is_search(), now_search);
            assert!(
                !(self.overlay.is_search() && self.overlay.is_phone_drawer())
            );
        }

        #[rule]
        fn toggle_phone_drawer(&mut self, _tc: TestCase) {
            let was_drawer = self.overlay.is_phone_drawer();
            let changed = self.overlay.toggle_phone_drawer(self.is_phone);
            if self.is_phone {
                assert_eq!(changed, Some(!was_drawer));
                assert_eq!(self.overlay.is_phone_drawer(), !was_drawer);
            } else {
                assert!(!self.overlay.is_phone_drawer());
                assert_eq!(
                    changed,
                    if was_drawer { Some(false) } else { None }
                );
            }
        }

        #[rule]
        fn toggle_inspector_overlay(&mut self, _tc: TestCase) {
            let was = self.overlay.is_inspector();
            let now = self.overlay.toggle_inspector();
            assert_eq!(now, !was);
            assert_eq!(self.overlay.is_inspector(), now);
            assert!(!(self.overlay.is_inspector() && self.overlay.is_search()));
            assert!(
                !(self.overlay.is_inspector()
                    && self.overlay.is_phone_drawer())
            );
        }

        #[rule]
        fn resize(&mut self, tc: TestCase) {
            let next_phone = tc.draw(gs::booleans());
            let was_drawer = self.overlay.is_phone_drawer();
            self.is_phone = next_phone;
            let closed = self.overlay.on_resize(next_phone);
            assert_eq!(closed, !next_phone && was_drawer);
            if !next_phone {
                assert!(!self.overlay.is_phone_drawer());
            }
        }

        #[rule]
        fn dismiss_top_overlay(&mut self, _tc: TestCase) {
            let prev_popover = self.popover;
            let prev_overlay = self.overlay;
            if self.popover.close() {
                // Closing a composer popover must not touch the shell overlay.
                assert!(prev_popover.is_open());
                assert_eq!(self.popover, ComposerPopover::Closed);
                assert_eq!(self.overlay, prev_overlay);
            } else {
                let dismissed = self.overlay.dismiss();
                if prev_overlay == ShellOverlay::None {
                    assert_eq!(dismissed, None);
                } else {
                    assert_eq!(dismissed, Some(prev_overlay));
                    assert_eq!(self.overlay, ShellOverlay::None);
                }
            }
        }

        #[rule]
        fn type_local_edit(&mut self, tc: TestCase) {
            let text = tc.draw(gs::sampled_from(vec![
                "",
                "acme",
                "acme-app",
                "192.168.1.10:7443",
                "ABC-123",
            ]));
            self.synced.edit = TextEdit::new(text);
            self.local_dirty = true;
        }

        #[rule]
        fn push_and_reproject(&mut self, _tc: TestCase) {
            let typed = self.synced.text().to_owned();
            self.synced.push_to_workspace(|v| self.ws_field = v);
            self.local_dirty = false;
            assert_eq!(self.ws_field, typed);

            // Re-projecting the unchanged workspace value must never clobber `typed`.
            self.synced.pull_from_workspace(self.ws_field.clone());
            assert_eq!(self.synced.text(), typed);
        }

        #[rule]
        fn workspace_updates_field(&mut self, tc: TestCase) {
            let next = tc.draw(gs::sampled_from(vec![
                "",
                "server-renamed",
                "synced-project",
            ]));
            // Only simulate an authoritative workspace update when local edits
            // have already been flushed (matching `update_workspace`'s contract).
            if !self.local_dirty {
                self.ws_field = next.to_owned();
                self.synced.pull_from_workspace(self.ws_field.clone());
                assert_eq!(self.synced.text(), next);
            }
        }

        #[rule]
        fn clear_synced_field(&mut self, _tc: TestCase) {
            self.synced.clear();
            self.ws_field.clear();
            self.local_dirty = false;
            assert_eq!(self.synced.text(), "");
        }

        #[invariant]
        fn invariants_hold(&self, _tc: TestCase) {
            // Search and PhoneDrawer are mutually exclusive by construction.
            assert!(
                !(self.overlay.is_search() && self.overlay.is_phone_drawer())
            );
            // PhoneDrawer can never be active outside phone layout.
            if !self.is_phone {
                assert!(!self.overlay.is_phone_drawer());
            }
        }
    }

    #[hegel::test(test_cases = 100)]
    fn ui_machines_state_machine_invariants(tc: TestCase) {
        hegel::stateful::machine(UiMachinesModel::new())
            .steps(40)
            .run(tc);
    }
}
