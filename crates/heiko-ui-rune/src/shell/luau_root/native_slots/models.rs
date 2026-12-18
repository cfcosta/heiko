//! Native Rune slot drawers for the Models page (account panels, TypeSafe key
//! entry, and agent secret key entry).

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use rune::El;

use crate::{
    RuneShellState,
    shell::{
        ContentFrame,
        luau_root::{
            scoped_plugin::Mounted,
            secret_slot::{
                SecretFieldSpec,
                SecretSlotSpec,
                draw_secret_entry_slot,
            },
            ui_state::models::{
                agent_keys,
                decide_settings,
                models_page::Accounts,
            },
        },
    },
};

pub(crate) fn draw_accounts(
    accounts: &Accounts,
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    mounts: &BTreeMap<&'static str, Mounted>,
) -> El {
    let wide = frame.viewport.0 >= 1100.0 && !frame.layout.is_phone();
    let width = if wide {
        340.0
    } else {
        (frame.viewport.0 - 64.0).clamp(180.0, 680.0)
    };
    let panels = accounts.panels().iter().enumerate().filter_map(
        |(index, (provider, node))| {
            let mounted = mounts.get(provider)?;
            Some(crate::plugins::plugin_tree_scoped(
                state,
                provider,
                &format!("{}panel-{index}", mounted.key()),
                node,
                heiko_ui_state::plugins::Origin::default(),
                width,
                mounted.tree_scope(),
            ))
        },
    );
    let mut list = rune::col()
        .key("model-account-panels")
        .w_full()
        .min_w(0.)
        .min_h(0.)
        .px(heiko_ui_kit_rune::theme::sp(2.0))
        .scroll(Default::default())
        .children(panels);
    list = if wide {
        list.h_full()
    } else {
        list.max_h(280.0)
    };
    list
}

pub(crate) fn draw_decide_key_entry(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    entry_state: &Arc<Mutex<decide_settings::KeyEntryState>>,
) -> Option<El> {
    let (ticket, field_key, error) =
        decide_settings::active_entry_spec(state, entry_state)?;
    let save_state = Arc::clone(entry_state);
    Some(draw_secret_entry_slot(
        state,
        frame.theme,
        entry_state,
        ticket,
        SecretSlotSpec {
            slot_key: "decide-key-entry-slot",
            caption: None,
            fields: vec![SecretFieldSpec {
                field_key,
                dom_key: "decide-key-input",
                label: "TypeSafe key",
                placeholder: "TypeSafe key, then Enter",
                max_len: decide_settings::MAX_KEY_BYTES,
                secure: true,
                submit_on_enter: true,
            }],
            error,
            confirm_label: "Save key",
            confirm_key: "decide-key-save",
            cancel_key: "decide-key-cancel",
        },
        move |s| decide_settings::confirm_key(s, &save_state, ticket),
    ))
}

pub(crate) fn draw_agent_key_entry(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    entry_state: &Arc<Mutex<agent_keys::KeyEntryState>>,
) -> Option<El> {
    let (ticket, mode, name_field_key, value_field_key, error) =
        agent_keys::active_entry_spec(state, entry_state)?;
    let confirm_state = Arc::clone(entry_state);
    match mode {
        agent_keys::KeyEntryMode::Set { fixed_name } => {
            let mut fields = Vec::new();
            let caption = if let Some(name) = fixed_name {
                Some(format!("Set key {name}"))
            } else {
                fields.push(SecretFieldSpec {
                    field_key: name_field_key,
                    dom_key: "agent-keys-name-input",
                    label: "Key name",
                    placeholder: "github",
                    max_len: agent_keys::MAX_NAME_BYTES,
                    secure: false,
                    submit_on_enter: false,
                });
                None
            };
            fields.push(SecretFieldSpec {
                field_key: value_field_key,
                dom_key: "agent-keys-value-input",
                label: "Secret value",
                placeholder: "Secret value, then Enter",
                max_len: agent_keys::MAX_VALUE_BYTES,
                secure: true,
                submit_on_enter: true,
            });
            Some(draw_secret_entry_slot(
                state,
                frame.theme,
                entry_state,
                ticket,
                SecretSlotSpec {
                    slot_key: "agent-keys-entry-slot",
                    caption,
                    fields,
                    error,
                    confirm_label: "Save key",
                    confirm_key: "agent-keys-save",
                    cancel_key: "agent-keys-cancel",
                },
                move |s| agent_keys::confirm_set(s, &confirm_state, ticket),
            ))
        }
        agent_keys::KeyEntryMode::ConfirmRemove { name } => {
            Some(draw_secret_entry_slot(
                state,
                frame.theme,
                entry_state,
                ticket,
                SecretSlotSpec {
                    slot_key: "agent-keys-entry-slot",
                    caption: Some(format!("Remove key {name}?")),
                    fields: Vec::new(),
                    error: None,
                    confirm_label: "Confirm remove",
                    confirm_key: "agent-keys-confirm-remove",
                    cancel_key: "agent-keys-cancel",
                },
                move |s| agent_keys::confirm_remove(s, &confirm_state, ticket),
            ))
        }
    }
}
