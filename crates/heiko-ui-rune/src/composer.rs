//! Native composer and run footer mounted by Luau new-run, inbox, and transcript slices.

/// Which surface hosts the composer field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    NewRun,
    Run,
    Preview,
}

use std::rc::Rc;

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{Theme, Type, control, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtProject, AtRun};
use heiko_ui_state::{
    route::Route,
    view::{Ending, RunView},
    workspace::headless::HeadlessWorkspace,
};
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
    machines::ComposerPopover,
    plugins::{contributions_by, drawn_point},
    state::{RuneShellState, ShellAction, ShellLayout},
};

fn composer_model_name(s: &RuneShellState) -> String {
    // This is the model for the next turn, not the model of the last reply.
    s.with_workspace(|ws| {
        let catalog = &ws.synced.catalog;
        let active = catalog
            .models
            .default_for(crate::state::default_agent(catalog))
            .model;
        catalog
            .models
            .options
            .iter()
            .find(|m| m.id == active)
            .or_else(|| catalog.models.options.first())
            .map(|m| m.id.clone())
            .unwrap_or_else(|| "gpt-6.2-sol".to_owned())
    })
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
        Mode::Preview,
    )
}

pub(crate) fn composer_mode(
    workspace: &HeadlessWorkspace,
    run: Option<&RunView>,
) -> Option<Mode> {
    match workspace.route() {
        Route::NewRun if workspace.active_project_id().is_some() => {
            Some(Mode::NewRun)
        }
        Route::Run(_) if run.is_some_and(|run| run.ending.is_none()) => {
            Some(Mode::Run)
        }
        Route::Inbox { done: false, .. } => {
            let target = workspace.composer_target_run()?;
            workspace
                .synced
                .runs
                .iter()
                .any(|entry| {
                    entry.id == target
                        && entry.ending.is_none()
                        && workspace.run_in_active_project(entry)
                })
                .then_some(Mode::Preview)
        }
        _ => None,
    }
}

pub(crate) fn draw_scoped_composer(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    permits: ComposerAuthority,
) -> Option<El> {
    let mode = state.with_workspace(|workspace| {
        composer_mode(workspace, workspace.selected_client_run().run())
    })?;
    let (verb, placeholder, look) = match mode {
        Mode::NewRun => ("Start", "Describe the task", ComposerLook::New),
        Mode::Run => (
            "Send",
            "Steer the run",
            if layout.is_phone() {
                ComposerLook::Phone
            } else {
                ComposerLook::Run
            },
        ),
        Mode::Preview => {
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

fn popover_box(key: &'static str, max_h: Option<f32>, t: &Theme) -> El {
    let box_el = col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .padding(sp(1.5))
        .gap(sp(0.5))
        .radius(radius::BOX)
        .fill(t.raised)
        .border(size::LINE, t.border_strong);
    match max_h {
        Some(h) => box_el.max_h(h).scroll(ScrollSpec {
            stick_bottom: false,
        }),
        None => box_el,
    }
}

fn popover_option(
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    let mut item = row()
        .key(key)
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
        .gap(sp(2.0))
        .radius(radius::CONTROL)
        .hover_fill(t.card)
        .cursor(Cursor::Pointer)
        .on_press(on_press);
    if active {
        item = item.fill(t.card);
    }
    item
}

fn picker_word_btn(
    key: &'static str,
    text_label: &str,
    aria_label: impl Into<String>,
    popover: ComposerPopover,
    t: &Theme,
) -> El {
    pieces::word(text_label, t)
        .key(key)
        .role("button")
        .label(aria_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(move |state: &mut RuneShellState| {
            state.apply(ShellAction::ToggleComposerPopover(popover));
        })
}

fn hint_kbd_btn(
    glyph: &'static str,
    key: &'static str,
    label: &'static str,
    popover: ComposerPopover,
    t: &Theme,
) -> El {
    pieces::kbd(glyph, t)
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            state.apply(ShellAction::ToggleComposerPopover(popover));
        })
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
                &mut state.ignored_edit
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
                    && state.composer_popover != ComposerPopover::Slash)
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
    mode: Mode,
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
        let mut popover = popover_box("slash-popover", None, t);
        for (idx, cmd) in suggestions.into_iter().enumerate() {
            let cmd_name = cmd.name.to_owned();
            popover = popover.child(
                popover_option(
                    format!("slash-{}", cmd.name.trim_start_matches('/')),
                    cmd.name,
                    idx == 0,
                    t,
                    move |state| {
                        state.apply(ShellAction::ApplySlashCommand(
                            cmd_name.clone(),
                        ));
                    },
                )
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

    if s.composer_popover.is(ComposerPopover::Model) {
        let models: Vec<(String, String, bool)> = s.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let active_model = catalog
                .models
                .default_for(crate::state::default_agent(catalog))
                .model;
            catalog
                .models
                .options
                .iter()
                .map(|option| {
                    let provider =
                        catalog.models.provider_label_for(&option.id);
                    let provider = if provider.is_empty() {
                        option.provider.clone()
                    } else {
                        provider.to_owned()
                    };
                    (option.id.clone(), provider, option.id == active_model)
                })
                .collect()
        });
        if !models.is_empty() {
            let mut picker =
                popover_box("model-picker-popover", Some(260.0), t);
            for (model_id, provider, active) in models {
                let id = model_id.clone();
                picker = picker.child(
                    popover_option(
                        format!("pick-model-{model_id}"),
                        model_id.clone(),
                        active,
                        t,
                        move |state| {
                            state.apply(ShellAction::ActivateModel(id.clone()));
                        },
                    )
                    .child(
                        text(&model_id)
                            .font(text_style(Type::CONTROL))
                            .color(if active { t.accent_text } else { t.text })
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        text(&provider)
                            .font(text_style(Type::CAPTION))
                            .color(t.muted)
                            .shrink_by(0.0),
                    ),
                );
            }
            container = container.child(picker);
        }
    }

    if s.composer_popover.is(ComposerPopover::Effort) {
        let mut picker = popover_box("effort-picker-popover", None, t);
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
                popover_option(
                    format!("pick-effort-{label}"),
                    label,
                    active,
                    t,
                    move |state| {
                        state.apply(ShellAction::SetEffort(effort));
                    },
                )
                .child(
                    text(label)
                        .font(text_style(Type::CONTROL))
                        .color(if active { t.accent_text } else { t.text }),
                ),
            );
        }
        container = container.child(picker);
    }

    if has_speed_picker && s.composer_popover.is(ComposerPopover::Speed) {
        let mut picker = popover_box("speed-picker-popover", None, t);
        for speed in s.composer_speeds() {
            let active = s.selected_speed == speed;
            let label = speed.label();
            picker = picker.child(
                popover_option(
                    format!("pick-speed-{}", label.to_ascii_lowercase()),
                    label,
                    active,
                    t,
                    move |state| {
                        state.apply(ShellAction::SetSpeed(speed));
                    },
                )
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

    if s.composer_popover.is(ComposerPopover::Issue) && is_new {
        let mut picker = popover_box("issue-picker-popover", Some(240.0), t);
        let (picked, project) = s.with_workspace(|ws| {
            (
                ws.new_run_issue().map(str::to_owned),
                ws.active_project_id(),
            )
        });
        let none_active = picked.is_none();
        picker = picker.child(
            popover_option(
                "pick-issue-none",
                "No issue",
                none_active,
                t,
                |state| {
                    state.apply(ShellAction::SelectIssue(None));
                },
            )
            .child(
                text("No issue")
                    .font(text_style(Type::CONTROL))
                    .color(if none_active { t.accent_text } else { t.text }),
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
                        popover_option(
                            format!("pick-issue-{}", issue.id),
                            issue.title.clone(),
                            active,
                            t,
                            move |state| {
                                state.apply(ShellAction::SelectIssue(Some(
                                    id.clone(),
                                )));
                            },
                        )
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

    if s.composer_popover.is(ComposerPopover::Mention) {
        let repo_names: Vec<String> = s.with_workspace(|ws| {
            ws.synced
                .catalog
                .listed()
                .take(12)
                .map(|repo| repo.name.clone())
                .collect()
        });
        if !repo_names.is_empty() {
            let mut picker = popover_box("mention-popover", Some(200.0), t);
            for repo_name in repo_names {
                let mention_label = format!("@{repo_name}");
                let mention_key = format!("mention-repo-{repo_name}");
                let display_name = repo_name.clone();
                picker = picker.child(
                    popover_option(
                        mention_key,
                        display_name,
                        false,
                        t,
                        move |state| {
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
                        },
                    )
                    .child(
                        text(mention_label)
                            .font(text_style(Type::CONTROL))
                            .color(t.text)
                            .truncate(),
                    ),
                );
            }
            container = container.child(picker);
        }
    }

    let _ = (wrap_field, mode);
    let field = draw_composer_field(
        s,
        is_new,
        placeholder,
        t,
        permits.clone(),
        submit.clone(),
    );

    let draft_key = s.active_draft_key();
    let draft_attachments = draft_key
        .as_deref()
        .map(|key| s.draft_media.attachments_for(key))
        .unwrap_or(&[]);
    let input_area = if draft_attachments.is_empty()
        && s.composer_images.is_empty()
    {
        field
    } else {
        let mut chips = row()
            .key("composer-attachments")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(1.5))
            .mb(sp(2.0));
        let owner_key = draft_key.clone().unwrap_or_default();
        for (idx, (image, draft_att_id)) in draft_attachments
            .iter()
            .map(|item| (&item.image, Some(item.id.clone())))
            .chain(s.composer_images.iter().map(|img| (img, None)))
            .enumerate()
        {
            let meta = image.size_label();
            let remove_key = owner_key.clone();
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
                    text(&image.label)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .max_w(180.0)
                        .truncate(),
                )
                .child(text(meta).font(text_style(Type::SMALL)).color(t.dim))
                .child(
                    el().key(format!("composer-attachment-remove-{idx}"))
                        .role("button")
                        .label(format!("Remove {}", image.label))
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .px(sp(1.0))
                        .radius(radius::CONTROL)
                        .hover_fill(t.card)
                        .on_press(move |state: &mut RuneShellState| {
                            if let Some(att_id) = draft_att_id.as_deref() {
                                if state.draft_media.remove(&remove_key, att_id)
                                {
                                    state.keep_composing_on_fork_source();
                                }
                            } else {
                                state.apply(ShellAction::RemoveComposerImage(
                                    idx,
                                ));
                            }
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

    let model_btn = picker_word_btn(
        "composer-model-picker",
        &model,
        model.clone(),
        ComposerPopover::Model,
        t,
    );
    let effort_label = s.selected_effort.label();
    let effort_btn = picker_word_btn(
        "composer-effort-picker",
        effort_label,
        effort_label,
        ComposerPopover::Effort,
        t,
    );
    let issue_label = s
        .with_workspace(|ws| ws.new_run_issue().map(str::to_owned))
        .unwrap_or_else(|| "no issue".to_owned());
    let issue_btn = picker_word_btn(
        "composer-issue-picker",
        &issue_label,
        issue_label.clone(),
        ComposerPopover::Issue,
        t,
    );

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
        sentence.push(Phrase::Word(picker_word_btn(
            "composer-speed-picker",
            speed_label,
            format!("Speed: {speed_label}"),
            ComposerPopover::Speed,
            t,
        )));
    }
    let sentence = pieces::with_sentence(sentence, t);

    let hints = vec![
        hint_kbd_btn(
            "@",
            "composer-mention-btn",
            "Mention",
            ComposerPopover::Mention,
            t,
        ),
        hint_kbd_btn(
            "/",
            "composer-slash-btn",
            "Slash commands",
            ComposerPopover::Slash,
            t,
        ),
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
        if may_submit.as_ref().is_none_or(|allows| allows(state)) {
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
                    if permits.as_ref().is_none_or(|allows| allows(state)) {
                        state.apply(ShellAction::SaveForLater)
                    }
                })
        };
        actions.push(save_button.key("composer-save-later"));
    }
    if submit.is_none() {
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
        draw_composer(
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
            None,
            None,
            true,
            Mode::Run,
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

pub(crate) fn draw_new_run_composer(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    installation: u64,
) -> Option<El> {
    let project = state.with_workspace(|ws| ws.active_project_id());
    let permits: ComposerAuthority = Rc::new(move |s| {
        matches!(
            &s.window_root,
            crate::shell::root::ActiveRoot::Installed {
                installation: active,
                ..
            } if *active == installation
        ) && s.with_workspace(|workspace| {
            workspace.route() == &Route::NewRun
                && workspace.active_project_id() == project
        })
    });
    draw_scoped_composer(state, layout, theme, permits)
}
