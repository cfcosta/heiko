//! Native composer and run footer mounted by Luau new-run, inbox, and transcript slices.

pub(crate) mod media;

use std::rc::Rc;

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{Theme, Type, control, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtProject, AtRun};
pub(crate) use heiko_ui_shell::ComposerMode as Mode;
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

fn render_ended_run_bar(ending: &Ending, is_phone: bool, t: &Theme) -> El {
    let actions = pieces::btn("New run", BtnKind::Primary, BtnSize::Small, t)
        .key("run-ended-new-run-btn")
        .on_press(|state: &mut RuneShellState| {
            state.navigate_workspace(Route::NewRun);
        });

    let msg = text(ending.headline())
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
        Route::NewRun if workspace.can_launch() => Some(Mode::NewRun),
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

fn work_option(
    key: impl Into<String>,
    label: &str,
    active: bool,
    action: ShellAction,
    t: &Theme,
) -> El {
    popover_option(key, label.to_owned(), active, t, move |state| {
        state.apply(action.clone());
    })
    .child(
        text(label)
            .font(text_style(Type::CONTROL))
            .color(if active { t.accent_text } else { t.text })
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    )
}

fn new_work_picker(s: &RuneShellState, t: &Theme) -> Option<El> {
    match s.composer_popover {
        ComposerPopover::Checkout => Some(s.with_workspace(|ws| {
            let picked = ws.new_run_checkout();
            let mut picker =
                popover_box("checkout-picker-popover", Some(240.0), t).child(
                    work_option(
                        "pick-checkout-none",
                        "No checkout",
                        picked.is_none(),
                        ShellAction::SelectCheckout(None),
                        t,
                    ),
                );
            for repo in ws.synced.catalog.listed() {
                picker = picker.child(work_option(
                    format!("pick-checkout-{}", repo.id.0),
                    &repo.name,
                    picked == Some(&repo.id),
                    ShellAction::SelectCheckout(Some(repo.id.clone())),
                    t,
                ));
            }
            picker
        })),
        ComposerPopover::Issue => {
            let (picked, project) = s.with_workspace(|ws| {
                (ws.new_run_issue().map(str::to_owned), ws.project.clone())
            });
            let mut picker =
                popover_box("issue-picker-popover", Some(240.0), t).child(
                    work_option(
                        "pick-issue-none",
                        "No issue",
                        picked.is_none(),
                        ShellAction::SelectIssue(None),
                        t,
                    ),
                );
            for (_, book) in
                contributions_by(s, points::ISSUES, &AtProject { project })
            {
                for issue in &book.issues {
                    picker = picker.child(
                        work_option(
                            format!("pick-issue-{}", issue.id),
                            &issue.title,
                            picked.as_ref() == Some(&issue.id),
                            ShellAction::SelectIssue(Some(issue.id.clone())),
                            t,
                        )
                        .child(pieces::mono_pill(&issue.id, t)),
                    );
                }
            }
            Some(picker)
        }
        _ => None,
    }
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
            let suggestions = state.slash_suggestions();
            if let Some(command) =
                suggestions.get(state.selected_slash(suggestions.len()))
            {
                if may_enter.as_ref().is_none_or(|allows| allows(state)) {
                    state.select_slash(command);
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
            .on_key_preview(|state: &mut RuneShellState, event, tx| {
                if state.composer.is_composing()
                    || event.mods != rune::Mods::default()
                {
                    return false;
                }
                match event.key {
                    rune::Key::Escape => state.dismiss_slash_suggestions(),
                    rune::Key::Down | rune::Key::Up => {
                        let Some(key) = state
                            .move_slash_selection(event.key == rune::Key::Down)
                        else {
                            return false;
                        };
                        tx.scroll_into_view_in("slash-popover", key);
                        true
                    }
                    _ => false,
                }
            })
            .on_any_press(|state: &mut RuneShellState, _, p, _| {
                if p.x < 0.0 || p.y < 0.0 || p.x >= p.w || p.y >= p.h {
                    state.dismiss_slash_suggestions();
                }
            });
        let mut popover = popover_box("slash-popover", Some(240.0), t);
        let selected = s.selected_slash(suggestions.len());
        for (idx, cmd) in suggestions.into_iter().enumerate() {
            let choice = cmd.clone();
            popover = popover.child(
                popover_option(
                    cmd.key(),
                    cmd.name,
                    idx == selected,
                    t,
                    move |state| state.select_slash(&choice),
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

    if s.composer_popover == ComposerPopover::Model {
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

    if s.composer_popover == ComposerPopover::Effort {
        let mut picker = popover_box("effort-picker-popover", None, t);
        let efforts = s.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let choice = catalog
                .models
                .default_for(crate::state::default_agent(catalog));
            catalog.models.efforts(&choice.model)
        });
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

    if has_speed_picker && s.composer_popover == ComposerPopover::Speed {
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

    if is_new && let Some(picker) = new_work_picker(s, t) {
        container = container.child(picker);
    }

    if s.composer_popover == ComposerPopover::Mention {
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
    let input_area = if draft_attachments.is_empty() {
        field
    } else {
        let mut chips = row()
            .key("composer-attachments")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(1.5))
            .mb(sp(2.0));
        for (idx, attachment) in draft_attachments.iter().enumerate() {
            let image = &attachment.image;
            let id = attachment.id.clone();
            let meta = image.size_label();
            let remove_key = draft_key.clone();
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
                            if let Some(key) = remove_key.as_deref() {
                                state.draft_media.remove(key, &id);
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
    let mut sentence = Vec::new();
    if is_new {
        let (issue, checkout) = s.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let checkout = match ws.new_run_checkout() {
                Some(id) => Some(catalog.checkout_name(id).to_owned()),
                None if catalog.listed().next().is_some() => {
                    Some("no checkout".to_owned())
                }
                None => None,
            };
            (
                ws.new_run_issue().unwrap_or("no issue").to_owned(),
                checkout,
            )
        });
        if let Some(label) = checkout {
            sentence.push(Phrase::Said("in".to_owned()));
            sentence.push(Phrase::Word(picker_word_btn(
                "composer-checkout-picker",
                &crate::shell::luau_root::display_capped(&label, 28),
                label,
                ComposerPopover::Checkout,
                t,
            )));
        }
        sentence.push(Phrase::Said("for".to_owned()));
        sentence.push(Phrase::Word(picker_word_btn(
            "composer-issue-picker",
            &issue,
            issue.clone(),
            ComposerPopover::Issue,
            t,
        )));
    }
    sentence.extend([
        Phrase::Said("with".to_owned()),
        Phrase::Word(model_btn),
        Phrase::Word(effort_btn),
    ]);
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
        render_ended_run_bar(ending, is_phone, t)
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
    let project = state.with_workspace(|ws| ws.project.clone());
    let permits: ComposerAuthority = Rc::new(move |s| {
        matches!(
            &s.window_root,
            crate::shell::root::ActiveRoot::Installed {
                installation: active,
                ..
            } if *active == installation
        ) && s.with_workspace(|workspace| {
            workspace.route() == &Route::NewRun
                && workspace.project.clone() == project
        })
    });
    draw_scoped_composer(state, layout, theme, permits)
}
