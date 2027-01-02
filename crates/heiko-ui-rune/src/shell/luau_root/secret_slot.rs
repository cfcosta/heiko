//! Unified trusted native secret-entry state and slot renderer shared by
//! `agent_keys`, `decide_settings` and `connect`.
//!
//! Secret values live exclusively in window-local `plugin_inputs` keyed by a
//! per-session [`MountId`] ticket, are wiped on cancel/reconcile/submit, and
//! never enter Luau props, snapshots, or synced CRDT fields.

use std::sync::{Arc, Mutex};

use heiko_ui_client::binding::MountId;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use heiko_ui_plugin::{
    client_surface::OperationId,
    credentials::{Edit, KeyValue, PluginKey, Target},
};
use heiko_ui_state::WorkspaceEvent;
use rune::{El, TextEdit, col, edit_access, row, text, text_input};

use crate::{
    RuneShellState,
    state::submission::{PendingSaves, Save},
};

pub(crate) type Saves = PendingSaves<Target>;

/// Trusted native secret-entry states held by [`RuneShellState`].
#[derive(Clone, Default)]
pub(crate) struct SecretEntries {
    pub(crate) decide:
        Arc<Mutex<super::ui_state::models::decide_settings::KeyEntryState>>,
    pub(crate) agent_keys: Arc<Mutex<super::agent_keys::KeyEntryState>>,
    pub(crate) provider:
        Arc<Mutex<super::ui_state::models::connect::KeyEntryState>>,
}

impl SecretEntries {
    pub(crate) fn reconcile_all(state: &mut RuneShellState) {
        Arc::clone(&state.secret_entries.decide)
            .lock()
            .expect("decide key editor")
            .reconcile(state);
        Arc::clone(&state.secret_entries.agent_keys)
            .lock()
            .expect("agent key editor")
            .reconcile(state);
        Arc::clone(&state.secret_entries.provider)
            .lock()
            .expect("provider key editor")
            .reconcile(state);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Progress {
    Ready,
    Pending,
    Failed,
}

pub(super) fn progress(state: &RuneShellState, target: &Target) -> Progress {
    match state.key_saves.get(target) {
        Some(save) if save.pending() => Progress::Pending,
        Some(_) => Progress::Failed,
        None => Progress::Ready,
    }
}

pub(super) fn submit(state: &mut RuneShellState, change: Edit) {
    let target = change.target();
    let request = OperationId::new();
    let save = Save::started(target.plugin(), request, ());
    state.key_saves.insert(target, save);
    state
        .pending_workspace_events
        .push(WorkspaceEvent::EditKey { change, request });
}

/// Overwrites and removes a single secret input buffer from both
/// `plugin_inputs` and `synced_plugin_inputs`.
pub(crate) fn plugin_keys_available(state: &RuneShellState) -> bool {
    super::plugin_helpers::is_desktop_local(state, true)
}

pub(crate) fn submit_plugin(
    state: &mut RuneShellState,
    key: PluginKey,
    field: &str,
) {
    let raw = take_and_wipe_input(state, field);
    if !plugin_keys_available(state) || raw.trim().is_empty() {
        return;
    }
    let target = Target::Plugin(key.clone());
    if progress(state, &target) == Progress::Pending {
        return;
    }
    match KeyValue::parse(&raw) {
        Ok(value) => submit(state, Edit::Plugin { key, value }),
        Err(error) => {
            state.key_saves.insert(target, Save::failed(error, ()));
        }
    }
}

pub(super) fn wipe_input(state: &mut RuneShellState, field_key: &str) {
    if let Some(edit) = state.plugin_inputs.get_mut(field_key) {
        edit.clear();
    }
    state.plugin_inputs.remove(field_key);
    state.synced_plugin_inputs.remove(field_key);
}

/// Extracts a secret input's text and immediately wipes it from native state.
pub(super) fn take_and_wipe_input(
    state: &mut RuneShellState,
    field_key: &str,
) -> String {
    let text = state
        .plugin_inputs
        .remove(field_key)
        .map(|mut edit| std::mem::take(&mut edit.text))
        .unwrap_or_default();
    state.synced_plugin_inputs.remove(field_key);
    text
}

/// Scope predicate binding a secret-entry session to a specific route/state.
pub(crate) trait SecretScope: PartialEq + 'static {
    fn matches(&self, state: &RuneShellState) -> bool;
}

/// Active native secret-entry session bound to a scope `S`, a ticket
/// [`MountId`] and its input fields.
pub(super) struct SecretEntrySession<S, const N: usize> {
    pub(super) scope: S,
    pub(super) ticket: MountId,
    pub(super) field_keys: [String; N],
    pub(super) error: Option<String>,
}

/// Per-root trusted secret-entry state. Never serialized into Luau props,
/// plans, snapshots, or synced CRDT fields.
pub(crate) struct SecretEntryState<S, const N: usize> {
    session: Option<SecretEntrySession<S, N>>,
}

impl<S, const N: usize> Default for SecretEntryState<S, N> {
    fn default() -> Self {
        Self { session: None }
    }
}

impl<S, const N: usize> SecretEntryState<S, N> {
    pub(super) fn session(&self) -> Option<&SecretEntrySession<S, N>> {
        self.session.as_ref()
    }

    pub(super) fn is_active_for(&self, scope: &S) -> bool
    where
        S: PartialEq,
    {
        self.session
            .as_ref()
            .is_some_and(|session| &session.scope == scope)
    }

    pub(super) fn matches_ticket(
        &self,
        state: &RuneShellState,
        ticket: MountId,
    ) -> bool
    where
        S: SecretScope,
    {
        self.session.as_ref().is_some_and(|session| {
            session.ticket == ticket && session.scope.matches(state)
        })
    }

    /// Wipes and drops any active session whose scope no longer matches `state`.
    pub(crate) fn reconcile(&mut self, state: &mut RuneShellState)
    where
        S: SecretScope,
    {
        let stale = self
            .session
            .as_ref()
            .is_some_and(|session| !session.scope.matches(state));
        if stale {
            self.clear(state);
        }
    }

    /// Wipes all buffers for the active session and clears it.
    pub(crate) fn clear(&mut self, state: &mut RuneShellState) {
        if let Some(session) = self.session.take() {
            for key in &session.field_keys {
                wipe_input(state, key);
            }
        }
    }

    /// Opens a fresh ticketed session, clearing any previous session and
    /// allocating wiped `plugin_inputs` keys for each prefix in `key_prefixes`.
    pub(super) fn open(
        &mut self,
        state: &mut RuneShellState,
        scope: S,
        key_prefixes: [&str; N],
    ) -> Option<MountId> {
        self.clear(state);
        let ticket = MountId::allocate().ok()?;
        let field_keys = key_prefixes.map(|prefix| {
            let key = format!("{prefix}{ticket:?}");
            wipe_input(state, &key);
            key
        });
        self.session = Some(SecretEntrySession {
            scope,
            ticket,
            field_keys,
            error: None,
        });
        Some(ticket)
    }

    /// Extracts a workspaceion from the active session if its scope still matches
    /// `state`.
    pub(super) fn active_session<T>(
        &self,
        state: &RuneShellState,
        extract: impl FnOnce(&SecretEntrySession<S, N>) -> T,
    ) -> Option<T>
    where
        S: SecretScope,
    {
        let session = self.session.as_ref()?;
        session.scope.matches(state).then(|| extract(session))
    }

    /// A stale ticket cannot touch a newer session. Invalid input keeps
    /// the editor open. Success or a scope change clears all fields.
    pub(super) fn submit<T>(
        &mut self,
        state: &mut RuneShellState,
        ticket: MountId,
        read: impl FnOnce(
            &mut RuneShellState,
            &S,
            &[String; N],
        ) -> Result<T, &'static str>,
    ) -> Option<T>
    where
        S: SecretScope,
    {
        let session = self.session.as_mut().filter(|s| s.ticket == ticket)?;
        if !session.scope.matches(state) {
            self.clear(state);
            return None;
        }
        match read(state, &session.scope, &session.field_keys) {
            Ok(submission) => {
                self.clear(state);
                Some(submission)
            }
            Err(message) => {
                session.error = Some(message.to_owned());
                None
            }
        }
    }

    /// Cancels the session matching `ticket` and wipes its input buffers.
    pub(super) fn cancel_ticket(
        &mut self,
        state: &mut RuneShellState,
        ticket: MountId,
    ) -> bool {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            self.clear(state);
            true
        } else {
            false
        }
    }
}

/// Descriptor for one native `text_input` inside [`draw_secret_entry_slot`].
pub(super) struct SecretFieldSpec {
    pub(super) field_key: String,
    pub(super) dom_key: &'static str,
    pub(super) label: &'static str,
    pub(super) placeholder: &'static str,
    pub(super) max_len: usize,
    pub(super) secure: bool,
    pub(super) submit_on_enter: bool,
}

/// Layout and copy specification for [`draw_secret_entry_slot`].
pub(super) struct SecretSlotSpec {
    pub(super) slot_key: &'static str,
    pub(super) caption: Option<String>,
    pub(super) fields: Vec<SecretFieldSpec>,
    pub(super) error: Option<String>,
    pub(super) confirm_label: &'static str,
    pub(super) confirm_key: &'static str,
    pub(super) cancel_key: &'static str,
}

/// Renders a trusted native secret-entry slot bound to `host` and `ticket`,
/// with optional caption, zero or more guarded `text_input` fields, optional
/// validation error, and Confirm/Cancel buttons.
pub(super) fn draw_secret_entry_slot<S, const N: usize>(
    state: &RuneShellState,
    theme: &Theme,
    host: &Arc<Mutex<SecretEntryState<S, N>>>,
    ticket: MountId,
    spec: SecretSlotSpec,
    on_confirm: impl Fn(&mut RuneShellState) + Clone + 'static,
) -> El
where
    S: SecretScope,
{
    let mut body = col().key(spec.slot_key).w_full().min_w(0.).gap(sp(2.));

    if let Some(caption) = spec.caption {
        body = body.child(
            text(caption)
                .font(text_style(Type::CAPTION))
                .color(theme.dim),
        );
    }

    for field in spec.fields {
        let fallback = if field.secure {
            TextEdit::new("").secure()
        } else {
            TextEdit::new("")
        };
        let edit_ref = state
            .plugin_inputs
            .get(&field.field_key)
            .unwrap_or(&fallback);
        let edit_key = field.field_key;
        let active_host = Arc::clone(host);
        let secure = field.secure;

        let mut input = text_input(edit_ref, text_style(Type::BODY))
            .key(field.dom_key)
            .label(field.label)
            .color(theme.text)
            .placeholder(field.placeholder, theme.dim)
            .single_line()
            .max_len(field.max_len)
            .grow(1.0)
            .min_w(0.)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                let active = active_host
                    .lock()
                    .expect("secret entry state")
                    .matches_ticket(s, ticket);
                if !active {
                    wipe_input(s, &edit_key);
                    return &mut s.ignored_edit;
                }
                s.plugin_inputs.entry(edit_key.clone()).or_insert_with(|| {
                    if secure {
                        TextEdit::new("").secure()
                    } else {
                        TextEdit::new("")
                    }
                })
            }));

        if field.submit_on_enter {
            let submit_cb = on_confirm.clone();
            input = input.on_submit(move |s: &mut RuneShellState, _| {
                submit_cb(s);
            });
        }

        body = body
            .child(super::plugin_helpers::draw_input_box(theme, None, input));
    }

    if let Some(message) = spec.error {
        body = body.child(
            text(message)
                .font(text_style(Type::CAPTION))
                .color(theme.red),
        );
    }

    let cancel_host = Arc::clone(host);
    let actions = row().gap(sp(2.)).children([
        pieces::btn(
            spec.confirm_label,
            BtnKind::Primary,
            BtnSize::Small,
            theme,
        )
        .key(spec.confirm_key)
        .on_press(move |s: &mut RuneShellState| {
            on_confirm(s);
        }),
        pieces::btn("Cancel", BtnKind::Secondary, BtnSize::Small, theme)
            .key(spec.cancel_key)
            .on_press(move |s: &mut RuneShellState| {
                cancel_host
                    .lock()
                    .expect("secret entry state")
                    .cancel_ticket(s, ticket);
            }),
    ]);

    body.child(actions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct DesktopOnlyScope(bool);

    impl SecretScope for DesktopOnlyScope {
        fn matches(&self, state: &RuneShellState) -> bool {
            self.0 && state.mode().is_desktop()
        }
    }

    #[test]
    fn secret_entry_lifecycle_wipes_buffers_and_rejects_stale_tickets() {
        let mut state = RuneShellState::new_workspace(1280.0);
        let mut entry: SecretEntryState<DesktopOnlyScope, 1> =
            SecretEntryState::default();

        let t1 = entry
            .open(&mut state, DesktopOnlyScope(true), ["__test-secret-"])
            .expect("ticket 1");
        let k1 = entry.session().expect("session 1").field_keys[0].clone();
        state
            .plugin_inputs
            .insert(k1.clone(), TextEdit::new("bad").secure());

        // Validation failure keeps session open and records error.
        let res: Option<String> =
            entry.submit(&mut state, t1, |s, _, [field]| {
                let raw = take_and_wipe_input(s, field);
                if raw == "bad" {
                    Err("invalid key")
                } else {
                    Ok(raw)
                }
            });
        assert_eq!(res, None);
        assert!(!state.plugin_inputs.contains_key(&k1));
        assert_eq!(
            entry.session().and_then(|s| s.error.as_deref()),
            Some("invalid key")
        );

        // Opening a second session clears the first and invalidates t1.
        let t2 = entry
            .open(&mut state, DesktopOnlyScope(true), ["__test-secret-"])
            .expect("ticket 2");
        assert_ne!(t1, t2);
        assert!(!entry.matches_ticket(&state, t1));
        assert!(entry.matches_ticket(&state, t2));
        assert!(!entry.cancel_ticket(&mut state, t1));

        let k2 = entry.session().expect("session 2").field_keys[0].clone();
        state
            .plugin_inputs
            .insert(k2.clone(), TextEdit::new("good-secret").secure());

        // Valid submit extracts value, wipes buffer, and clears session.
        let submitted = entry.submit(&mut state, t2, |s, _, [field]| {
            Ok(take_and_wipe_input(s, field))
        });
        assert_eq!(submitted.as_deref(), Some("good-secret"));
        assert!(entry.session().is_none());
        assert!(!state.plugin_inputs.contains_key(&k2));
    }

    #[test]
    fn reconcile_clears_session_and_wipes_buffer_when_scope_changes() {
        let mut state = RuneShellState::new_workspace(1280.0);
        let mut entry: SecretEntryState<DesktopOnlyScope, 1> =
            SecretEntryState::default();

        entry
            .open(&mut state, DesktopOnlyScope(true), ["__test-secret-"])
            .expect("ticket");
        let key = entry.session().expect("session").field_keys[0].clone();
        state
            .plugin_inputs
            .insert(key.clone(), TextEdit::new("ephemeral").secure());

        // Switching to remote mode invalidates DesktopOnlyScope.
        state.use_remote_shell();
        entry.reconcile(&mut state);
        assert!(entry.session().is_none());
        assert!(!state.plugin_inputs.contains_key(&key));
    }
}
