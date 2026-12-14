#![allow(dead_code)]

//! Unified trusted native secret-entry state and slot renderer shared by
//! `agent_keys` and `decide_settings`.
//!
//! Secret values live exclusively in window-local `plugin_inputs` keyed by a
//! per-session [`MountId`] ticket, are wiped on cancel/reconcile/submit, and
//! never enter Luau props, snapshots, or synced CRDT fields.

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

/// Validates a non-empty trimmed token with no whitespace or control
/// characters, bounded by `max_bytes`.
pub(super) fn validate_no_whitespace_or_control(
    raw: &str,
    max_bytes: usize,
) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > max_bytes
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(trimmed)
}

/// Validates a non-empty trimmed value with no control characters, bounded by
/// `max_bytes`.
pub(super) fn validate_no_control(raw: &str, max_bytes: usize) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > max_bytes
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed)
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
pub(super) struct SecretEntryState<S, M> {
    session: Option<SecretEntrySession<S, M>>,
}

impl<S, M> Default for SecretEntryState<S, M> {
    fn default() -> Self {
        Self { session: None }
    }
}

impl<S, M> SecretEntryState<S, M> {
    pub(super) fn session(&self) -> Option<&SecretEntrySession<S, M>> {
        self.session.as_ref()
    }

    pub(super) fn session_mut(
        &mut self,
    ) -> Option<&mut SecretEntrySession<S, M>> {
        self.session.as_mut()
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
        scope_matches: impl Fn(&S, &RuneShellState) -> bool,
    ) -> bool {
        self.session.as_ref().is_some_and(|session| {
            session.ticket == ticket && scope_matches(&session.scope, state)
        })
    }

    /// Wipes and drops any active session whose scope no longer matches `state`.
    pub(super) fn reconcile(
        &mut self,
        state: &mut RuneShellState,
        scope_matches: impl Fn(&S, &RuneShellState) -> bool,
    ) {
        let stale_keys = self.session.as_ref().and_then(|session| {
            (!scope_matches(&session.scope, state))
                .then(|| session.field_keys.clone())
        });
        if let Some(keys) = stale_keys {
            for key in &keys {
                wipe_input(state, key);
            }
            self.session = None;
        }
    }

    /// Wipes all buffers for the active session and clears it.
    pub(super) fn clear(&mut self, state: &mut RuneShellState) {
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

    /// Cancels the session matching `ticket` and wipes its input buffers.
    pub(super) fn cancel_ticket(
        &mut self,
        state: &mut RuneShellState,
        ticket: MountId,
    ) -> bool {
        let matches = self
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket);
        if !matches {
            return false;
        }
        self.clear(state);
        true
    }

    /// Records a validation error on the session matching `ticket`.
    pub(super) fn set_error(&mut self, ticket: MountId, error: String) -> bool {
        if let Some(session) = self.session.as_mut()
            && session.ticket == ticket
        {
            session.error = Some(error);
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
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            self.session.take()
        } else {
            None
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
pub(super) struct SecretSlotSpec<'a> {
    pub(super) slot_key: &'static str,
    pub(super) caption: Option<String>,
    pub(super) fields: Vec<SecretFieldSpec>,
    pub(super) error: Option<&'a str>,
    pub(super) confirm_label: &'static str,
    pub(super) confirm_key: &'static str,
    pub(super) cancel_key: &'static str,
}

/// Renders a trusted native secret-entry slot with optional caption, zero or
/// more guarded `text_input` fields, optional validation error, and
/// Confirm/Cancel buttons.
pub(super) fn draw_secret_entry_slot(
    state: &RuneShellState,
    theme: &Theme,
    spec: SecretSlotSpec<'_>,
    is_active: impl Fn(&RuneShellState) -> bool + Clone + 'static,
    on_confirm: impl Fn(&mut RuneShellState) + Clone + 'static,
    on_cancel: impl Fn(&mut RuneShellState) + 'static,
) -> El {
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
        let edit_key = field.field_key.clone();
        let active_check = is_active.clone();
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
                if !active_check(s) {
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

    let confirm_cb = on_confirm;
    let actions = row().gap(sp(2.)).children([
        pieces::btn(
            spec.confirm_label,
            BtnKind::Primary,
            BtnSize::Small,
            theme,
        )
        .key(spec.confirm_key)
        .on_press(move |s: &mut RuneShellState| {
            confirm_cb(s);
        }),
        pieces::btn("Cancel", BtnKind::Secondary, BtnSize::Small, theme)
            .key(spec.cancel_key)
            .on_press(move |s: &mut RuneShellState| {
                on_cancel(s);
            }),
    ]);

    body.child(actions)
}
