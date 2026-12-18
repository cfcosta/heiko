//! Unified trusted native secret-entry state and slot renderer shared by
//! `agent_keys` and `decide_settings`.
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
use rune::{El, TextEdit, col, edit_access, row, text, text_input};

use crate::RuneShellState;

/// Overwrites and removes a single secret input buffer from both
/// `plugin_inputs` and `synced_plugin_inputs`.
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
        .map(|edit| edit.text.clone())
        .unwrap_or_default();
    state.synced_plugin_inputs.remove(field_key);
    text
}

fn validate_trimmed(
    raw: &str,
    max_bytes: usize,
    reject_whitespace: bool,
) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > max_bytes
        || trimmed
            .chars()
            .any(|c| c.is_control() || (reject_whitespace && c.is_whitespace()))
    {
        return None;
    }
    Some(trimmed)
}

/// Validates a non-empty trimmed token with no whitespace or control
/// characters, bounded by `max_bytes`.
pub(super) fn validate_no_whitespace_or_control(
    raw: &str,
    max_bytes: usize,
) -> Option<&str> {
    validate_trimmed(raw, max_bytes, true)
}

/// Validates a non-empty trimmed value with no control characters, bounded by
/// `max_bytes`.
pub(super) fn validate_no_control(raw: &str, max_bytes: usize) -> Option<&str> {
    validate_trimmed(raw, max_bytes, false)
}

/// Scope predicate binding a secret-entry session to a specific route/state.
pub(crate) trait SecretScope: PartialEq + 'static {
    fn matches(&self, state: &RuneShellState) -> bool;
}

/// Active native secret-entry session bound to a scope `S`, a ticket
/// [`MountId`], and a provider-specific mode `M`.
pub(super) struct SecretEntrySession<S, M> {
    pub(super) scope: S,
    pub(super) ticket: MountId,
    pub(super) mode: M,
    pub(super) field_keys: Vec<String>,
    pub(super) error: Option<String>,
}

/// Per-root trusted secret-entry state. Never serialized into Luau props,
/// plans, snapshots, or synced CRDT fields.
pub(crate) struct SecretEntryState<S, M> {
    session: Option<SecretEntrySession<S, M>>,
}

impl<S, M> Default for SecretEntryState<S, M> {
    fn default() -> Self {
        Self { session: None }
    }
}

impl<S, M> AsRef<Self> for SecretEntryState<S, M> {
    fn as_ref(&self) -> &Self {
        self
    }
}

impl<S, M> AsMut<Self> for SecretEntryState<S, M> {
    fn as_mut(&mut self) -> &mut Self {
        self
    }
}

impl<S, M> SecretEntryState<S, M> {
    pub(super) fn session(&self) -> Option<&SecretEntrySession<S, M>> {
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
        mode: M,
        key_prefixes: &[&str],
    ) -> Option<MountId> {
        self.clear(state);
        let ticket = MountId::allocate().ok()?;
        let mut field_keys = Vec::with_capacity(key_prefixes.len());
        for prefix in key_prefixes {
            let key = format!("{prefix}{ticket:?}");
            wipe_input(state, &key);
            field_keys.push(key);
        }
        self.session = Some(SecretEntrySession {
            scope,
            ticket,
            mode,
            field_keys,
            error: None,
        });
        Some(ticket)
    }

    /// Extracts a projection from the active session if its scope still matches
    /// `state`.
    pub(super) fn active_session<T>(
        &self,
        state: &RuneShellState,
        extract: impl FnOnce(&SecretEntrySession<S, M>) -> T,
    ) -> Option<T>
    where
        S: SecretScope,
    {
        let session = self.session.as_ref()?;
        session.scope.matches(state).then(|| extract(session))
    }

    /// Extracts a projection from the active session matching `ticket` if its
    /// scope still matches `state`; wipes and clears the session if the ticket
    /// matches but the scope has gone stale.
    pub(super) fn verify_ticket<T>(
        &mut self,
        state: &mut RuneShellState,
        ticket: MountId,
        extract: impl FnOnce(&SecretEntrySession<S, M>) -> T,
    ) -> Option<T>
    where
        S: SecretScope,
    {
        let session = self.session.as_ref()?;
        if session.ticket != ticket {
            return None;
        }
        if session.scope.matches(state) {
            Some(extract(session))
        } else {
            self.clear(state);
            None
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

    /// Mutates the active session if it matches `ticket`.
    pub(super) fn with_ticket_mut(
        &mut self,
        ticket: MountId,
        f: impl FnOnce(&mut SecretEntrySession<S, M>),
    ) -> bool {
        if let Some(session) = self.session.as_mut()
            && session.ticket == ticket
        {
            f(session);
            return true;
        }
        false
    }

    /// Removes and returns the session if it matches `ticket` (without wiping
    /// buffers, for callers that already extracted/wiped them).
    pub(super) fn take_ticket(
        &mut self,
        ticket: MountId,
    ) -> Option<SecretEntrySession<S, M>> {
        self.session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
            .then(|| self.session.take())
            .flatten()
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
pub(super) fn draw_secret_entry_slot<H, S, M>(
    state: &RuneShellState,
    theme: &Theme,
    host: &Arc<Mutex<H>>,
    ticket: MountId,
    spec: SecretSlotSpec,
    on_confirm: impl Fn(&mut RuneShellState) + Clone + 'static,
) -> El
where
    H: AsRef<SecretEntryState<S, M>> + AsMut<SecretEntryState<S, M>> + 'static,
    S: SecretScope,
    M: 'static,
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
            .w_full()
            .min_w(0.)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                let active = active_host
                    .lock()
                    .expect("secret entry state")
                    .as_ref()
                    .matches_ticket(s, ticket);
                if !active {
                    wipe_input(s, &edit_key);
                    return s.client_editors.ignore();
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

        body = body.child(input);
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
                    .as_mut()
                    .cancel_ticket(s, ticket);
            }),
    ]);

    body.child(actions)
}
