//! Native composer and run footer mounted by Luau new-run, inbox, and transcript slices.

use std::rc::Rc;

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{Theme, Type, control, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtProject, AtRun};
use heiko_ui_state::{route::Route, view::Ending};
use rune::{
    Cursor,
    El,
    ScrollSpec,
    col,
    edit_access,
    el,
    row,
    text,
    text_input,
    tok,
};

use crate::{
    format::content_width,
    plugins::{contributions_by, drawn_point},
    state::{RuneShellState, ShellAction, ShellLayout},
};

fn composer_model_name(s: &RuneShellState) -> &str {
    // This is the model for the next turn, not the model of the last reply.
    s.models
        .iter()
        .find(|m| m.active)
        .or_else(|| s.models.first())
        .map(|m| m.id.as_str())
        .unwrap_or("gpt-6.2-sol")
}

fn render_ended_run_bar(
    ending: &Ending,
    parent: Option<&heiko_agent::tool::RunId>,
    is_phone: bool,
    t: &Theme,
) -> El {
    let (headline, parent_target) = match ending {
        Ending::Merged { .. } => {
            ("Merged. This run takes no more messages.", None)
        }
        Ending::Landed { on, .. } => (
            "Landed on its parent. This run takes no more messages.",
            Some(on.clone()),
        ),
        Ending::Dropped => {
            ("Dropped. This run takes no more messages.", parent.cloned())
        }
    };

    let mut actions = row().center_y().flex_wrap().gap(sp(2.0));
    if let Some(parent_id) = parent_target {
        actions = actions.child(
            pieces::btn(
                "Open parent run",
                BtnKind::Secondary,
                BtnSize::Small,
                t,
            )
            .key("run-ended-open-parent-btn")
            .on_press(move |state: &mut RuneShellState| {
                state.navigate_workspace(Route::Run(parent_id.clone()));
            }),
        );
    }
    actions = actions.child(
        pieces::btn("New run", BtnKind::Primary, BtnSize::Small, t)
            .key("run-ended-new-run-btn")
            .on_press(|state: &mut RuneShellState| {
                state.navigate_workspace(Route::NewRun);
            }),
    );

    let msg = text(headline)
        .font(text_style(Type::CONTROL))
        .color(t.text_soft)
        .wrap_anywhere()
        .shrink();

    let inner = if is_phone {
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(2.5))
            .child(msg)
            .child(actions)
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .justify_between()
            .gap(sp(3.0))
            .child(el().grow(1.0).min_w(0.0).child(msg))
            .child(actions)
    };

    col()
        .key("run-ended-bar")
        .w_full()
        .min_w(0.0)
        .pt(sp(3.0))
        .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
        .child(inner)
}

pub(crate) type ComposerAuthority = Rc<dyn Fn(&RuneShellState) -> bool>;
pub(crate) type ComposerSubmit = Rc<dyn Fn(&mut RuneShellState)>;

pub(crate) fn draw_inbox_reply(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    permits: ComposerAuthority,
    submit: ComposerSubmit,
) -> El {
    draw_composer(
        state,
        layout,
        "Send",
        "Or answer in your own words",
        ComposerLook::Run,
        theme,
        Some(permits),
        Some(submit),
        true,
        heiko_ui_client::composer::Mode::Preview,
    )
}

pub(crate) fn draw_scoped_composer(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    permits: ComposerAuthority,
) -> Option<El> {
    let mode = state.with_workspace(|workspace| {
        crate::shell::client_children::composer_mode(
            workspace,
            workspace.selected_client_run().run(),
        )
    })?;
    let (verb, placeholder, look) = match mode {
        heiko_ui_client::composer::Mode::NewRun => {
            ("Start", "Describe the task", ComposerLook::New)
        }
        heiko_ui_client::composer::Mode::Run => (
            "Send",
            "Steer the run",
            if layout.is_phone() {
                ComposerLook::Phone
            } else {
                ComposerLook::Run
            },
        ),
        heiko_ui_client::composer::Mode::Preview => {
            ("Send", "Or answer in your own words", ComposerLook::Run)
        }
    };
    Some(draw_composer(
        state,
        layout,
        verb,
        placeholder,
        look,
        theme,
        Some(permits),
        None,
        false,
        mode,
    ))
}

fn composer_bar(
    state: &RuneShellState,
    layout: ShellLayout,
    verb: &'static str,
    placeholder: &str,
    look: ComposerLook,
    theme: &Theme,
) -> El {
    let mode = if look == ComposerLook::New {
        heiko_ui_client::composer::Mode::NewRun
    } else {
        heiko_ui_client::composer::Mode::Run
    };
    draw_composer(
        state,
        layout,
        verb,
        placeholder,
        look,
        theme,
        None,
        None,
        true,
        mode,
    )
}

fn draw_composer_field(
    s: &RuneShellState,
    is_new: bool,
    placeholder: &str,
    t: &Theme,
    permits: Option<ComposerAuthority>,
    submit: Option<ComposerSubmit>,
) -> El {
    let field_style = text_style(if is_new {
        Type::COMPOSER_LARGE
    } else {
        Type::COMPOSER
    });
    let may_edit = permits.clone();
    let may_notify = permits.clone();
    let may_paste = permits.clone();
    let may_enter = permits;
    let field = text_input(&s.composer, field_style)
        .key("composer-input")
        .label("Prompt")
        .w_full()
        .min_w(0.0)
        .min_h(if is_new {
            size::COMPOSER_NEW
        } else {
            control::MEDIUM
        })
        .color(t.text)
        .placeholder(placeholder, t.dim)
        .on_edit(edit_access(move |state: &mut RuneShellState| {
            if may_edit.as_ref().is_none_or(|allows| allows(state)) {
                &mut state.composer
            } else {
                state.client_editors.ignore()
            }
        }))
        .on_input_change(move |state: &mut RuneShellState, _tx| {
            if may_notify.as_ref().is_none_or(|allows| allows(state)) {
                state.composer_input_changed();
            }
        })
        .on_input_paste(move |state: &mut RuneShellState, content, _tx| {
            may_paste.as_ref().is_none_or(|allows| allows(state))
                && state.attach_clipboard_content(content)
        })
        .on_submit(move |state: &mut RuneShellState, _tx| {
            if state.composer.is_composing()
                || (state.composer_popover.is_open()
                    && state.composer_popover
                        != crate::machines::ComposerPopover::Slash)
            {
                return;
            }
            if let Some(first) = state.slash_suggestions().first() {
                if may_enter.as_ref().is_none_or(|allows| allows(state)) {
                    state.apply(ShellAction::ApplySlashCommand(
                        first.name.to_owned(),
                    ));
                }
                return;
            }
            if may_enter.as_ref().is_none_or(|allows| allows(state)) {
                if let Some(submit) = &submit {
                    submit(state);
                } else {
                    state.apply(ShellAction::SubmitPrompt);
                }
            }
        });

    if s.focus_plugin_composer {
        field.on_mount(|state: &mut RuneShellState, tx| {
            if std::mem::take(&mut state.focus_plugin_composer) {
                tx.focus_when_shown("composer-input", false);
            }
        })
    } else {
        field
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_composer(
    s: &RuneShellState,
    layout: ShellLayout,
    submit_verb: &'static str,
    placeholder: &str,
    look: ComposerLook,
    t: &Theme,
    permits: Option<ComposerAuthority>,
    submit: Option<ComposerSubmit>,
    wrap_field: bool,
    mode: heiko_ui_client::composer::Mode,
) -> El {
    let suggestions = s.slash_suggestions();
    let is_new = look == ComposerLook::New;
    let model = composer_model_name(s).to_owned();
    let has_speed_picker = s.composer_speeds().count() > 1;

    let mut container = col().w_full().min_w(0.0).gap(sp(2.0));

    if !suggestions.is_empty() {
        container = container
            .on_key_preview(|state: &mut RuneShellState, event, _| {
                matches!(event.key, rune::Key::Escape)
                    && state.dismiss_slash_suggestions()
            })
            .on_any_press(|state: &mut RuneShellState, _, p, _| {
                if p.x < 0.0 || p.y < 0.0 || p.x >= p.w || p.y >= p.h {
                    state.dismiss_slash_suggestions();
                }
            });
        let mut popover = col()
            .key("slash-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong);

        for cmd in suggestions {
            let cmd_name = cmd.name.to_owned();
            popover = popover.child(
                row()
                    .key(format!("slash-{}", cmd.name.trim_start_matches('/')))
                    .role("button")
                    .label(cmd.name)
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .radius(radius::CONTROL)
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::ApplySlashCommand(
                            cmd_name.clone(),
                        ));
                    })
                    .child(
                        text(cmd.hint)
                            .font(text_style(Type::TOOL))
                            .color(t.accent_text)
                            .truncate(),
                    )
                    .child(
                        text(cmd.summary)
                            .font(text_style(Type::CAPTION))
                            .color(t.muted)
                            .truncate(),
                    ),
            );
        }
        container = container.child(popover);
    }

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Model)
        && !s.models.is_empty()
    {
        let mut picker = col()
            .key("model-picker-popover")
            .w_full()
            .min_w(0.0)
            .max_h(260.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });

        for m in &s.models {
            let id = m.id.clone();
            let active = m.active;
            picker = picker.child(
                row()
                    .key(format!("pick-model-{}", m.id))
                    .role("button")
                    .label(m.id.clone())
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .radius(radius::CONTROL)
                    .fill(if active {
                        t.card
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::ActivateModel(id.clone()));
                    })
                    .child(
                        text(&m.id)
                            .font(text_style(Type::CONTROL))
                            .color(if active { t.accent_text } else { t.text })
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        text(&m.provider)
                            .font(text_style(Type::CAPTION))
                            .color(t.muted)
                            .shrink_by(0.0),
                    ),
            );
        }
        container = container.child(picker);
    }

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Effort)
    {
        let mut picker = col()
            .key("effort-picker-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong);
        let efforts = [
            heiko_ui_state::models::Effort::Low,
            heiko_ui_state::models::Effort::Medium,
            heiko_ui_state::models::Effort::High,
            heiko_ui_state::models::Effort::Max,
        ];
        for effort in efforts {
            let active = s.selected_effort == effort;
            let label = effort.label();
            picker = picker.child(
                row()
                    .key(format!("pick-effort-{label}"))
                    .role("button")
                    .label(label)
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .center_y()
                    .justify_between()
                    .radius(radius::CONTROL)
                    .fill(if active {
                        t.card
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::SetEffort(effort));
                    })
                    .child(
                        text(label)
                            .font(text_style(Type::CONTROL))
                            .color(if active { t.accent_text } else { t.text }),
                    ),
            );
        }
        container = container.child(picker);
    }

    if has_speed_picker
        && s.composer_popover
            .is(crate::machines::ComposerPopover::Speed)
    {
        let mut picker = col()
            .key("speed-picker-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong);
        for speed in s.composer_speeds() {
            let active = s.selected_speed == speed;
            let label = speed.label();
            picker = picker.child(
                row()
                    .key(format!("pick-speed-{}", label.to_ascii_lowercase()))
                    .role("button")
                    .label(label)
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .center_y()
                    .justify_between()
                    .radius(radius::CONTROL)
                    .fill(if active {
                        t.card
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::SetSpeed(speed));
                    })
                    .child(
                        text(label)
                            .font(text_style(Type::CONTROL))
                            .color(if active { t.accent_text } else { t.text }),
                    )
                    .child(
                        text(if speed.is_standard() {
                            "Default speed"
                        } else {
                            "Increased usage"
                        })
                        .font(text_style(Type::CAPTION))
                        .color(t.muted),
                    ),
            );
        }
        container = container.child(picker);
    }

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Issue)
        && is_new
    {
        let mut picker = col()
            .key("issue-picker-popover")
            .w_full()
            .min_w(0.0)
            .max_h(240.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        let (picked, project) = s.with_workspace(|ws| {
            (
                ws.new_run_issue().map(str::to_owned),
                ws.active_project_id(),
            )
        });
        let none_active = picked.is_none();
        picker = picker.child(
            row()
                .key("pick-issue-none")
                .role("button")
                .label("No issue")
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::ROW)
                .px(sp(2.5))
                .py(sp(1.5))
                .center_y()
                .radius(radius::CONTROL)
                .fill(if none_active {
                    t.card
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover_fill(t.card)
                .cursor(Cursor::Pointer)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::SelectIssue(None));
                })
                .child(
                    text("No issue").font(text_style(Type::CONTROL)).color(
                        if none_active { t.accent_text } else { t.text },
                    ),
                ),
        );
        // Only the active project's issues: a pick is that project's.
        if let Some(project) = project {
            let at = AtProject { project };
            for (_, book) in contributions_by(s, points::ISSUES, &at) {
                for issue in book.issues.iter().take(16) {
                    let id = issue.id.clone();
                    let active = picked.as_deref() == Some(id.as_str());
                    picker = picker.child(
                        row()
                            .key(format!("pick-issue-{}", issue.id))
                            .role("button")
                            .label(issue.title.clone())
                            .focusable(true)
                            .w_full()
                            .min_w(0.0)
                            .min_h(size::ROW)
                            .px(sp(2.5))
                            .py(sp(1.5))
                            .center_y()
                            .justify_between()
                            .gap(sp(2.0))
                            .radius(radius::CONTROL)
                            .fill(if active {
                                t.card
                            } else {
                                rune::Color::TRANSPARENT
                            })
                            .hover_fill(t.card)
                            .cursor(Cursor::Pointer)
                            .on_press(move |state: &mut RuneShellState| {
                                state.apply(ShellAction::SelectIssue(Some(
                                    id.clone(),
                                )));
                            })
                            .child(
                                text(&issue.title)
                                    .font(text_style(Type::CONTROL))
                                    .color(if active {
                                        t.accent_text
                                    } else {
                                        t.text
                                    })
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            )
                            .child(pieces::mono_pill(&issue.id, t)),
                    );
                }
            }
        }
        container = container.child(picker);
    }

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Mention)
        && !s.repositories.is_empty()
    {
        let mut picker = col()
            .key("mention-popover")
            .w_full()
            .min_w(0.0)
            .max_h(200.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        for repo in s.repositories.iter().take(12) {
            let repo_name = repo.name.clone();
            picker = picker.child(
                row()
                    .key(format!("mention-repo-{}", repo.name))
                    .role("button")
                    .label(repo.name.clone())
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .center_y()
                    .radius(radius::CONTROL)
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        let cur = state.composer.text.to_owned();
                        let next = if cur.ends_with('@') {
                            format!("{cur}{repo_name} ")
                        } else if cur.is_empty() {
                            format!("@{repo_name} ")
                        } else {
                            format!("{cur} @{repo_name} ")
                        };
                        state.set_composer_text(next);
                        state.composer_popover.close();
                    })
                    .child(
                        text(format!("@{}", repo.name))
                            .font(text_style(Type::CONTROL))
                            .color(t.text)
                            .truncate(),
                    ),
            );
        }
        container = container.child(picker);
    }

    let field = if wrap_field {
        let base_permits = permits.clone();
        let submit_from_field = submit.clone();
        s.wrap_composer_field(layout, mode, |authority| {
            let combined: Option<ComposerAuthority> =
                match (&base_permits, authority) {
                    (Some(outer), Some(inner)) => {
                        let outer = Rc::clone(outer);
                        Some(Rc::new(move |state| outer(state) && inner(state)))
                    }
                    (Some(outer), None) => Some(Rc::clone(outer)),
                    (None, Some(inner)) => Some(inner),
                    (None, None) => None,
                };
            draw_composer_field(
                s,
                is_new,
                placeholder,
                t,
                combined,
                submit_from_field.clone(),
            )
        })
    } else {
        draw_composer_field(
            s,
            is_new,
            placeholder,
            t,
            permits.clone(),
            submit.clone(),
        )
    };

    let draft_key = s.with_workspace(|ws| ws.composer_draft_key());
    let draft_attachments = draft_key
        .as_deref()
        .map(|key| s.draft_media.attachments_for(key))
        .unwrap_or(&[]);
    let input_area = if !draft_attachments.is_empty() {
        let mut chips = row()
            .key("composer-attachments")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(1.5))
            .mb(sp(2.0));
        let owner_key = draft_key.clone().unwrap_or_default();
        for item in draft_attachments {
            let meta = item.image.size_label();
            let att_id = item.id.clone();
            let remove_key = owner_key.clone();
            let chip = row()
                .key(format!("composer-attachment-{}", item.id))
                .min_w(0.0)
                .center_y()
                .gap(sp(1.5))
                .py(sp(1.0))
                .pl(sp(2.0))
                .pr(sp(1.5))
                .fill(t.panel)
                .border(size::LINE, t.border)
                .radius(radius::CONTROL)
                .child(
                    text(&item.image.label)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .max_w(180.0)
                        .truncate(),
                )
                .child(text(meta).font(text_style(Type::SMALL)).color(t.dim))
                .child(
                    el().key(format!("composer-attachment-remove-{}", item.id))
                        .role("button")
                        .label(format!("Remove {}", item.image.label))
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .px(sp(1.0))
                        .radius(radius::CONTROL)
                        .hover_fill(t.card)
                        .on_press(move |state: &mut RuneShellState| {
                            state.draft_media.remove(&remove_key, &att_id);
                        })
                        .child(
                            text("×")
                                .font(text_style(Type::CONTROL))
                                .color(t.muted),
                        ),
                );
            chips = chips.child(chip);
        }
        col().w_full().min_w(0.0).child(chips).child(field)
    } else if s.composer_images.is_empty() {
        field
    } else {
        let mut chips = row()
            .key("composer-attachments")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(1.5))
            .mb(sp(2.0));
        for (idx, img) in s.composer_images.iter().enumerate() {
            let meta = img.size_label();
            let chip = row()
                .key(format!("composer-attachment-{idx}"))
                .min_w(0.0)
                .center_y()
                .gap(sp(1.5))
                .py(sp(1.0))
                .pl(sp(2.0))
                .pr(sp(1.5))
                .fill(t.panel)
                .border(size::LINE, t.border)
                .radius(radius::CONTROL)
                .child(
                    text(&img.label)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .max_w(180.0)
                        .truncate(),
                )
                .child(text(meta).font(text_style(Type::SMALL)).color(t.dim))
                .child(
                    el().key(format!("composer-attachment-remove-{idx}"))
                        .role("button")
                        .label(format!("Remove {}", img.label))
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .px(sp(1.0))
                        .radius(radius::CONTROL)
                        .hover_fill(t.card)
                        .on_press(move |state: &mut RuneShellState| {
                            state.apply(ShellAction::RemoveComposerImage(idx));
                        })
                        .child(
                            text("×")
                                .font(text_style(Type::CONTROL))
                                .color(t.muted),
                        ),
                );
            chips = chips.child(chip);
        }
        col().w_full().min_w(0.0).child(chips).child(field)
    };

    let model_btn = pieces::word(&model, t)
        .key("composer-model-picker")
        .role("button")
        .label(model.clone())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::ToggleComposerPopover(
                crate::machines::ComposerPopover::Model,
            ));
        });

    let effort_label = s.selected_effort.label();
    let effort_btn = pieces::word(effort_label, t)
        .key("composer-effort-picker")
        .role("button")
        .label(effort_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::ToggleComposerPopover(
                crate::machines::ComposerPopover::Effort,
            ));
        });

    let issue_label = s
        .with_workspace(|ws| ws.new_run_issue().map(str::to_owned))
        .unwrap_or_else(|| "no issue".to_owned());
    let issue_btn = pieces::word(&issue_label, t)
        .key("composer-issue-picker")
        .role("button")
        .label(issue_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::ToggleComposerPopover(
                crate::machines::ComposerPopover::Issue,
            ));
        });

    let mut sentence = if is_new {
        vec![
            Phrase::Said("for".to_owned()),
            Phrase::Word(issue_btn),
            Phrase::Said("with".to_owned()),
            Phrase::Word(model_btn),
            Phrase::Word(effort_btn),
        ]
    } else {
        vec![
            Phrase::Said("with".to_owned()),
            Phrase::Word(model_btn),
            Phrase::Word(effort_btn),
        ]
    };
    if has_speed_picker {
        let speed_label = s.selected_speed.label();
        sentence.push(Phrase::Word(
            pieces::word(speed_label, t)
                .key("composer-speed-picker")
                .role("button")
                .label(format!("Speed: {speed_label}"))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::ToggleComposerPopover(
                        crate::machines::ComposerPopover::Speed,
                    ));
                }),
        ));
    }
    let sentence = pieces::with_sentence(sentence, t);

    let hints = vec![
        pieces::kbd("@", t)
            .key("composer-mention-btn")
            .role("button")
            .label("Mention")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleComposerPopover(
                    crate::machines::ComposerPopover::Mention,
                ));
            }),
        pieces::kbd("/", t)
            .key("composer-slash-btn")
            .role("button")
            .label("Slash commands")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleComposerPopover(
                    crate::machines::ComposerPopover::Slash,
                ));
            }),
    ];

    let btn_sz = if layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Base
    };
    let may_submit = permits.clone();
    let submit_btn = pieces::btn_with(
        None,
        submit_verb,
        Some(pieces::kbd_on("↵", t)),
        BtnKind::Primary,
        btn_sz,
        false,
        t,
    )
    .key("composer-submit")
    .focusable(true)
    .motion(tok::motion::SNAPPY)
    .on_press(move |state: &mut RuneShellState| {
        if !state.composer_override_unavailable()
            && may_submit.as_ref().is_none_or(|allows| allows(state))
        {
            state.apply(ShellAction::SubmitPrompt);
        }
    });

    let mut actions = Vec::new();
    if is_new && !layout.is_phone() {
        let save = s.composer_save();
        let pending = save.is_some_and(crate::state::ComposerSave::pending);
        let label = if pending {
            "Saving…"
        } else if save.is_some_and(|save| save.error.is_some()) {
            "Retry save"
        } else {
            "Save for later"
        };
        let save_button = if pending {
            pieces::btn_disabled(label, BtnKind::Secondary, BtnSize::Base, t)
        } else {
            pieces::btn(label, BtnKind::Secondary, BtnSize::Base, t)
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if !state.composer_override_unavailable()
                        && permits.as_ref().is_none_or(|allows| allows(state))
                    {
                        state.apply(ShellAction::SaveForLater)
                    }
                })
        };
        actions.push(save_button.key("composer-save-later"));
    }
    if submit.is_none() && !s.composer_override_unavailable() {
        actions.push(submit_btn);
    }

    let shell =
        pieces::composer_shell(input_area, sentence, hints, actions, look, t)
            .mt(0.0)
            .mb(0.0);

    if is_new
        && let Some(save) = s.composer_save()
        && let Some(error) = &save.error
    {
        let mut recovery = row()
            .center_y()
            .flex_wrap()
            .gap(sp(1.0))
            .child(text(error).color(t.red).wrap());
        if s.composer_text() != save.submitted_text() {
            recovery = recovery.child(
                pieces::btn(
                    "Restore submitted draft",
                    BtnKind::Ghost,
                    BtnSize::Small,
                    t,
                )
                .key("composer-save-restore")
                .on_press(|state: &mut RuneShellState| {
                    state.dismiss_composer_save(true)
                }),
            );
        }
        container = container.child(
            recovery.child(
                pieces::btn("Dismiss", BtnKind::Ghost, BtnSize::Small, t)
                    .key("composer-save-dismiss")
                    .on_press(|state: &mut RuneShellState| {
                        state.dismiss_composer_save(false)
                    }),
            ),
        );
    }
    container.child(shell)
}

pub(crate) fn workspace_run_footer(
    s: &RuneShellState,
    run_id: &heiko_agent::tool::RunId,
    layout: ShellLayout,
    t: &Theme,
) -> Option<El> {
    let run = s.with_workspace(|ws| {
        ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
    })?;
    let pad_x = if layout.is_phone() { sp(3.5) } else { sp(6.0) };
    let thread_w = size::THREAD.min(content_width(s, layout));
    Some(workspace_run_footer_for(
        s, &run, layout, pad_x, thread_w, t,
    ))
}

fn workspace_run_footer_for(
    s: &RuneShellState,
    run: &heiko_ui_state::view::RunView,
    layout: ShellLayout,
    pad_x: f32,
    thread_w: f32,
    t: &Theme,
) -> El {
    let is_phone = layout.is_phone();
    let at_run = AtRun { run: run.info() };
    let composer_bands =
        drawn_point(s, points::COMPOSER_BAND, &at_run, thread_w);
    let answer_placeholder =
        contributions_by(s, points::COMPOSER_ANSWER, &at_run)
            .into_iter()
            .next()
            .map(|(_, ans)| ans.placeholder);
    let replaced = drawn_point(s, points::COMPOSER, &at_run, thread_w);
    let composer_inner = if let Some(ending) = &run.ending {
        render_ended_run_bar(ending, run.origin.parent(), is_phone, t)
    } else if !replaced.is_empty() {
        col().w_full().min_w(0.0).gap(sp(2.0)).children(replaced)
    } else {
        let placeholder =
            answer_placeholder.as_deref().unwrap_or("Steer the run");
        composer_bar(
            s,
            layout,
            "Send",
            placeholder,
            if is_phone {
                ComposerLook::Phone
            } else {
                ComposerLook::Run
            },
            t,
        )
    };

    let mut composer_stack =
        col().w_full().max_w(size::THREAD).min_w(0.0).gap(sp(2.0));
    if !composer_bands.is_empty() {
        composer_stack = composer_stack.children(composer_bands);
    }
    composer_stack = composer_stack.child(composer_inner);

    col()
        .w_full()
        .min_w(0.0)
        .items_center()
        .px(pad_x)
        .pb(sp(4.0))
        .child(composer_stack)
}
