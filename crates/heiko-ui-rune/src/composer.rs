//! Native composer and run footer mounted by Luau new-run, inbox, and transcript slices.

pub(crate) mod media;

use std::rc::Rc;

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{Theme, Type, control, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtProject, AtRun};
use heiko_ui_state::{
    route::Route,
    view::Ending,
    workspace::headless::ComposerTarget,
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
    shell::luau_root::ScreenScope,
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

/// A native editor may outlive the screen that drew it by one input frame.
/// Bind every action to that screen and to the specific draft it displayed.
/// The same inbox route can implicitly select a different waiting run.
struct Editor {
    screen: ScreenScope,
    installation: u64,
    draft: String,
}

impl Editor {
    fn capture(state: &RuneShellState, installation: u64) -> Option<Rc<Self>> {
        state.with_workspace(|ws| {
            ws.composer_target()?;
            if state.is_compact()
                && matches!(ws.route(), Route::Inbox { item: None, .. })
            {
                return None;
            }
            Some(Rc::new(Self {
                screen: ScreenScope::new(state, ws.route().clone(), ws.project),
                installation,
                draft: ws.composer_draft_key()?,
            }))
        })
    }

    fn active(&self, state: &RuneShellState) -> bool {
        state.window_root.installation() == Some(self.installation)
            && state.overlay == crate::machines::ShellOverlay::None
            && self.screen.active(state)
            && state.with_workspace(|ws| {
                ws.composer_target().is_some()
                    && ws.composer_draft_key().as_ref() == Some(&self.draft)
            })
    }

    fn paste(
        &self,
        state: &mut RuneShellState,
        content: &rune::ClipboardContent,
    ) -> bool {
        self.active(state) && state.draft_media.paste(&self.draft, content)
    }

    fn press<F>(self: &Rc<Self>, f: F) -> impl Fn(&mut RuneShellState) + use<F>
    where
        F: Fn(&mut RuneShellState) + 'static,
    {
        let editor = Rc::clone(self);
        move |state| {
            if editor.active(state) {
                f(state);
            }
        }
    }
}

/// Rune delivers an unfocused paste to the window instead of the input.
pub(crate) fn bind_window_paste(state: &RuneShellState, root: El) -> El {
    let Some(editor) = state
        .window_root
        .installation()
        .and_then(|id| Editor::capture(state, id))
    else {
        return root;
    };
    root.on_paste_content(move |state: &mut RuneShellState, content, _| {
        editor.paste(state, content);
    })
}

enum Composer<'a> {
    NewRun,
    Chat(&'a str),
    Inbox,
}

pub(crate) fn draw_inbox_reply(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    installation: u64,
    run: &heiko_agent::tool::RunId,
) -> Option<El> {
    if !state.with_workspace(|ws| {
        ws.inbox_preview_run().is_some_and(|entry| &entry.id == run)
    }) {
        return None;
    }
    let editor = Editor::capture(state, installation)?;
    Some(draw_composer(
        state,
        layout,
        theme,
        Composer::Inbox,
        &editor,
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
    editor: &Rc<Editor>,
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
        .on_press(editor.press(on_press));
    if active {
        item = item.fill(t.card);
    }
    item
}

fn work_option(
    editor: &Rc<Editor>,
    key: impl Into<String>,
    label: &str,
    active: bool,
    action: ShellAction,
    t: &Theme,
) -> El {
    popover_option(editor, key, label.to_owned(), active, t, move |state| {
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

fn new_work_picker(
    editor: &Rc<Editor>,
    s: &RuneShellState,
    t: &Theme,
) -> Option<El> {
    match s.composer_popover {
        ComposerPopover::Checkout => Some(s.with_workspace(|ws| {
            let picked = ws.new_run_checkout();
            let mut picker =
                popover_box("checkout-picker-popover", Some(240.0), t).child(
                    work_option(
                        editor,
                        "pick-checkout-none",
                        "No checkout",
                        picked.is_none(),
                        ShellAction::SelectCheckout(None),
                        t,
                    ),
                );
            for repo in ws.synced.catalog.listed() {
                picker = picker.child(work_option(
                    editor,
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
                (ws.new_run_issue().map(str::to_owned), ws.project)
            });
            let mut picker =
                popover_box("issue-picker-popover", Some(240.0), t).child(
                    work_option(
                        editor,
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
                            editor,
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
    editor: &Rc<Editor>,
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
        .on_press(editor.press(move |state| {
            state.apply(ShellAction::ToggleComposerPopover(popover))
        }))
}

fn hint_kbd_btn(
    editor: &Rc<Editor>,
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
        .on_press(editor.press(move |state| {
            state.apply(ShellAction::ToggleComposerPopover(popover))
        }))
}

fn draw_composer_field(
    s: &RuneShellState,
    is_new: bool,
    placeholder: &str,
    t: &Theme,
    editor: &Rc<Editor>,
) -> El {
    let field_style = text_style(if is_new {
        Type::COMPOSER_LARGE
    } else {
        Type::COMPOSER
    });
    let may_edit = editor.clone();
    let may_notify = editor.clone();
    let may_paste = editor.clone();
    let may_enter = editor.clone();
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
            if may_edit.active(state) {
                &mut state.composer
            } else {
                &mut state.ignored_edit
            }
        }))
        .on_input_change(move |state: &mut RuneShellState, _tx| {
            if may_notify.active(state) {
                state.composer_input_changed();
            }
        })
        .on_input_paste(move |state: &mut RuneShellState, content, _tx| {
            may_paste.paste(state, content)
        })
        .on_submit(move |state: &mut RuneShellState, _tx| {
            if !may_enter.active(state)
                || state.composer.is_composing()
                || (state.composer_popover.is_open()
                    && state.composer_popover != ComposerPopover::Slash)
            {
                return;
            }
            let suggestions = state.slash_suggestions();
            if let Some(command) =
                suggestions.get(state.selected_slash(suggestions.len()))
            {
                state.select_slash(command);
            } else {
                state.apply(ShellAction::SubmitPrompt);
            }
        });

    if s.focus_plugin_composer {
        let editor = editor.clone();
        field.on_mount(move |state: &mut RuneShellState, tx| {
            if editor.active(state)
                && std::mem::take(&mut state.focus_plugin_composer)
            {
                tx.focus_when_shown("composer-input", false);
            }
        })
    } else {
        field
    }
}

fn draw_composer(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
    composer: Composer<'_>,
    editor: &Rc<Editor>,
) -> El {
    let (placeholder, look) = match composer {
        Composer::NewRun => ("Describe the task", ComposerLook::New),
        Composer::Chat(placeholder) => (
            placeholder,
            if layout.is_phone() {
                ComposerLook::Phone
            } else {
                ComposerLook::Run
            },
        ),
        Composer::Inbox => ("Or answer in your own words", ComposerLook::Run),
    };
    let suggestions = s.slash_suggestions();
    let is_new = look == ComposerLook::New;
    let model = composer_model_name(s).to_owned();
    let has_speed_picker = s.composer_speeds().count() > 1;

    let mut container = col().w_full().min_w(0.0).gap(sp(2.0));

    if !suggestions.is_empty() {
        let keys = editor.clone();
        let outside = editor.clone();
        container = container
            .on_key_preview(move |state: &mut RuneShellState, event, tx| {
                if !keys.active(state)
                    || state.composer.is_composing()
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
            .on_any_press(move |state: &mut RuneShellState, _, p, _| {
                if outside.active(state)
                    && (p.x < 0.0 || p.y < 0.0 || p.x >= p.w || p.y >= p.h)
                {
                    state.dismiss_slash_suggestions();
                }
            });
        let mut popover = popover_box("slash-popover", Some(240.0), t);
        let selected = s.selected_slash(suggestions.len());
        for (idx, cmd) in suggestions.into_iter().enumerate() {
            let choice = cmd.clone();
            popover = popover.child(
                popover_option(
                    editor,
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
                        editor,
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
                    editor,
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
                    editor,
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

    if is_new && let Some(picker) = new_work_picker(editor, s, t) {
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
                        editor,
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

    let field = draw_composer_field(s, is_new, placeholder, t, editor);
    let draft_attachments = s.draft_media.attachments_for(&editor.draft);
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
            let id = attachment.id;
            let meta = image.size_label();
            let remove_key = editor.draft.clone();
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
                        .on_press(editor.press(move |state| {
                            state.draft_media.remove(&remove_key, id);
                        }))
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
        editor,
        "composer-model-picker",
        &model,
        model.clone(),
        ComposerPopover::Model,
        t,
    );
    let effort_label = s.selected_effort.label();
    let effort_btn = picker_word_btn(
        editor,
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
                editor,
                "composer-checkout-picker",
                &crate::shell::luau_root::display_capped(&label, 28),
                label,
                ComposerPopover::Checkout,
                t,
            )));
        }
        sentence.push(Phrase::Said("for".to_owned()));
        sentence.push(Phrase::Word(picker_word_btn(
            editor,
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
            editor,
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
            editor,
            "@",
            "composer-mention-btn",
            "Mention",
            ComposerPopover::Mention,
            t,
        ),
        hint_kbd_btn(
            editor,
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
    let mut actions = Vec::new();
    if is_new && !layout.is_phone() {
        let save = s.composer_save();
        let pending = save.is_some_and(|save| save.pending());
        let label = if pending {
            "Saving…"
        } else if save.is_some() {
            "Retry save"
        } else {
            "Save for later"
        };
        let save_button = if pending {
            pieces::btn_disabled(label, BtnKind::Secondary, BtnSize::Base, t)
        } else {
            pieces::btn(label, BtnKind::Secondary, BtnSize::Base, t)
                .focusable(true)
                .on_press(
                    editor
                        .press(|state| state.apply(ShellAction::SaveForLater)),
                )
        };
        actions.push(save_button.key("composer-save-later"));
    }
    if !matches!(composer, Composer::Inbox) {
        let verb = if is_new { "Start" } else { "Send" };
        actions.push(
            pieces::btn_with(
                None,
                verb,
                Some(pieces::kbd_on("↵", t)),
                BtnKind::Primary,
                btn_sz,
                false,
                t,
            )
            .key("composer-submit")
            .focusable(true)
            .motion(tok::motion::SNAPPY)
            .on_press(
                editor.press(|state| state.apply(ShellAction::SubmitPrompt)),
            ),
        );
    }

    let shell =
        pieces::composer_shell(input_area, sentence, hints, actions, look, t)
            .mt(0.0)
            .mb(0.0);

    if is_new
        && let Some(save) = s.composer_save()
        && let crate::state::submission::Status::Failed(error) = &save.status
    {
        let mut recovery = row()
            .center_y()
            .flex_wrap()
            .gap(sp(1.0))
            .child(text(error).color(t.red).wrap());
        if s.composer_text() != save.draft.as_str().unwrap_or_default() {
            recovery = recovery.child(
                pieces::btn(
                    "Restore submitted draft",
                    BtnKind::Ghost,
                    BtnSize::Small,
                    t,
                )
                .key("composer-save-restore")
                .on_press(
                    editor.press(|state| state.dismiss_composer_save(true)),
                ),
            );
        }
        container = container.child(
            recovery.child(
                pieces::btn("Dismiss", BtnKind::Ghost, BtnSize::Small, t)
                    .key("composer-save-dismiss")
                    .on_press(
                        editor
                            .press(|state| state.dismiss_composer_save(false)),
                    ),
            ),
        );
    }
    container.child(shell)
}

pub(crate) fn workspace_run_footer(
    s: &RuneShellState,
    run_id: &heiko_agent::tool::RunId,
    installation: u64,
    layout: ShellLayout,
    t: &Theme,
) -> Option<El> {
    let run = s.with_workspace(|ws| {
        ws.selected_client_run()
            .filter(|r| &r.id == run_id)
            .cloned()
    })?;
    let pad_x = if layout.is_phone() { sp(3.5) } else { sp(6.0) };
    let thread_w = size::THREAD.min(content_width(s, layout));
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
        let editor = Editor::capture(s, installation)?;
        draw_composer(s, layout, t, Composer::Chat(placeholder), &editor)
    };

    let mut composer_stack =
        col().w_full().max_w(size::THREAD).min_w(0.0).gap(sp(2.0));
    if !composer_bands.is_empty() {
        composer_stack = composer_stack.children(composer_bands);
    }
    composer_stack = composer_stack.child(composer_inner);

    Some(
        col()
            .w_full()
            .min_w(0.0)
            .items_center()
            .px(pad_x)
            .pb(sp(4.0))
            .child(composer_stack),
    )
}

pub(crate) fn draw_new_run_composer(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    installation: u64,
) -> Option<El> {
    if !state.with_workspace(|ws| {
        matches!(ws.composer_target(), Some(ComposerTarget::NewRun(_)))
    }) {
        return None;
    }
    let editor = Editor::capture(state, installation)?;
    Some(draw_composer(
        state,
        layout,
        theme,
        Composer::NewRun,
        &editor,
    ))
}
