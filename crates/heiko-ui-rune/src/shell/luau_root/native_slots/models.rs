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

pub(crate) fn draw_oauth_signin_slot<
    P: crate::shell::luau_root::oauth_adapter::OAuthProvider,
>(
    index: &crate::shell::luau_root::oauth_adapter::ProviderIndex<P>,
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    tracker: &Arc<
        Mutex<crate::shell::luau_root::oauth_adapter::ProviderTracker<P>>,
    >,
) -> Option<El> {
    use heiko_ui_kit_rune::{
        pieces::{self, BtnKind, BtnSize},
        theme::{Theme, Type, sp, text_style},
    };
    use rune::{TextEdit, col, edit_access, row, text_input};

    use crate::{
        DesktopAction,
        shell::luau_root::oauth_adapter::{
            SignInPhase,
            can_accept_input,
            submit_callback,
        },
    };

    let config = P::CONFIG;
    let view = &index.view;
    if !view.has_signin_slot || !config.computer_local(state) {
        return None;
    }
    let t = Theme::heiko();
    let sz = if frame.layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Small
    };
    let mut children: Vec<El> = Vec::new();

    if view.phase == SignInPhase::Waiting {
        let attempt = view.attempt;
        let expected_account = index.active_account_key().map(str::to_owned);
        let fallback = TextEdit::new("").secure();
        let edit_ref = state
            .plugin_inputs
            .get(config.paste_buffer_key)
            .unwrap_or(&fallback);
        let (tr_edit, tr_submit) = (Arc::clone(tracker), Arc::clone(tracker));
        let (acc_edit, acc_submit) =
            (expected_account.clone(), expected_account.clone());

        let paste = text_input(edit_ref, text_style(Type::BODY))
            .key(config.paste_input_id)
            .color(t.text)
            .placeholder(config.paste_placeholder, t.dim)
            .w_full()
            .min_w(0.0)
            .single_line()
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                if !can_accept_input(s, &tr_edit, attempt, acc_edit.as_deref())
                {
                    return &mut s.ignored_edit;
                }
                s.plugin_inputs
                    .entry(config.paste_buffer_key.to_owned())
                    .or_insert_with(|| TextEdit::new("").secure())
            }))
            .on_submit(move |s: &mut RuneShellState, _tx| {
                let submitted = s
                    .plugin_inputs
                    .get(config.paste_buffer_key)
                    .map(|edit| edit.text.clone())
                    .unwrap_or_default();
                let guard = tr_submit.lock().expect("oauth tracker");
                submit_callback(
                    config,
                    s,
                    &guard.inner,
                    attempt,
                    acc_submit.as_deref(),
                    &submitted,
                );
            });

        let open_btn = index.waiting_url().map(|url| {
            let url = url.to_owned();
            let tr_open = Arc::clone(tracker);
            pieces::btn(config.open_browser_label, BtnKind::Secondary, sz, &t)
                .key(config.open_browser_key)
                .on_press(move |s: &mut RuneShellState| {
                    if can_accept_input(
                        s,
                        &tr_open,
                        attempt,
                        expected_account.as_deref(),
                    ) {
                        s.push_desktop_action(DesktopAction::OpenUrl(
                            url.clone(),
                        ));
                    }
                })
        });

        if config.open_browser_before_paste {
            children.extend(open_btn);
            children.push(paste);
        } else {
            children.push(paste);
            children.extend(open_btn);
        }
    }

    let external_links = index.external_links();
    if !external_links.is_empty() {
        let mut buttons: Vec<El> = external_links
            .iter()
            .map(|link| {
                let url = link.url;
                pieces::btn(link.label, BtnKind::Secondary, sz, &t)
                    .key(link.key)
                    .on_press(move |s: &mut RuneShellState| {
                        if config.computer_local(s) {
                            s.push_desktop_action(DesktopAction::OpenUrl(
                                url.to_owned(),
                            ));
                        }
                    })
            })
            .collect();
        if buttons.len() == 1 {
            children.push(buttons.pop().expect("single external link button"));
        } else {
            children.push(row().gap(sp(1.0)).children(buttons));
        }
    }

    (!children.is_empty()).then(|| {
        col()
            .key(config.slot_dom_key)
            .w_full()
            .min_w(0.0)
            .gap(sp(1.0))
            .children(children)
    })
}
