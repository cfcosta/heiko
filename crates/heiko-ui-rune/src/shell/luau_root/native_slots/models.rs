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
            plugin_helpers::draw_input_box,
            scoped_plugin::Mounted,
            secret_slot::{
                SecretFieldSpec,
                SecretSlotSpec,
                draw_secret_entry_slot,
            },
            ui_state::models::{
                connect,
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
        344.0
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
    // Provider panels share the accounts pane's scroll position. A nested
    // full-height scroller pushes the controls below the measured page.
    rune::col()
        .key("model-account-panels")
        .w_full()
        .min_w(0.)
        .shrink_by(0.)
        .children(panels)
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

pub(crate) fn draw_provider_key_entry(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    entry_state: &Arc<Mutex<connect::KeyEntryState>>,
) -> Option<El> {
    let (ticket, spec) = connect::entry_spec(state, entry_state)?;
    let save_state = Arc::clone(entry_state);
    Some(draw_secret_entry_slot(
        state,
        frame.theme,
        entry_state,
        ticket,
        spec,
        move |s| connect::confirm(s, &save_state, ticket),
    ))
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

        let paste = draw_input_box(
            &t,
            None,
            text_input(edit_ref, text_style(Type::BODY))
                .key(config.paste_input_id)
                .label(format!("{} sign-in callback URL", config.display_name))
                .color(t.text)
                .placeholder(config.paste_placeholder, t.dim)
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .on_edit(edit_access(move |s: &mut RuneShellState| {
                    if !can_accept_input(
                        s,
                        &tr_edit,
                        attempt,
                        acc_edit.as_deref(),
                    ) {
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
                }),
        );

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
        let buttons: Vec<El> = external_links
            .iter()
            .map(|link| {
                let url = link.url;
                pieces::btn(link.label, BtnKind::Ghost, sz, &t)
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
        children.push(
            row()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .flex_wrap()
                .children(buttons),
        );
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
