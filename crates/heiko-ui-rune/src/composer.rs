//! Native composer and run footer of an open session.

pub(crate) mod media;
pub(crate) mod parts;

use std::rc::Rc;

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{Theme, Type, control, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtRun};
use rune::{El, col, edit_access, row, text, text_input};

use crate::{
    format::content_width,
    machines::ComposerPopover,
    plugins::{contributions_by, drawn_point},
    shell::luau_root::ScreenScope,
    state::{RuneShellState, ShellAction, ShellLayout, commands::Command},
};

pub(crate) const SLOT: &str = "composer";

/// A frame offers a composer only with a concrete submission target.
/// The root can place that editor once, or omit it.
#[derive(PartialEq)]
pub(crate) struct Slot {
    at: Box<AtRun>,
    screen: ScreenScope,
    draft: String,
}

impl Slot {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        state.with_workspace(|ws| {
            let run = ws.composer_target()?.info();
            Some(Self {
                at: Box::new(AtRun { run }),
                screen: ScreenScope::new(state, ws.route().clone(), ws.owner),
                draft: ws.composer_draft_key()?,
            })
        })
    }

    fn editor(&self, installation: u64) -> Rc<Editor> {
        Rc::new(Editor {
            screen: self.screen.clone(),
            draft: self.draft.clone(),
            installation,
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        layout: ShellLayout,
        theme: &Theme,
        installation: u64,
    ) -> El {
        let editor = self.editor(installation);
        run_footer(state, &self.at, &editor, layout, theme)
    }

    /// Rune delivers an unfocused paste to the window instead of the input.
    pub(crate) fn bind_paste(&self, installation: u64, root: El) -> El {
        let editor = self.editor(installation);
        root.on_paste_content(move |state: &mut RuneShellState, content, _| {
            editor.paste(state, content);
        })
    }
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

/// Fits eight full slash rows (border + padding + 8 rows + 7 gaps) without
/// clipping the eighth row mid-line.
const SLASH_POPOVER_MAX_H: f32 = 268.0;

fn slash_option_row(
    editor: &Rc<Editor>,
    cmd: Command,
    selected: bool,
    compact: bool,
    t: &Theme,
) -> El {
    let choice = cmd.clone();
    parts::slash_option_row(
        cmd.key(),
        &cmd.name,
        Some(cmd.hint.as_str()),
        &cmd.summary,
        selected,
        compact,
        t,
        editor.press(move |state| state.select_slash(&choice)),
    )
}

fn draw_composer_field(
    s: &RuneShellState,
    placeholder: &str,
    t: &Theme,
    editor: &Rc<Editor>,
) -> El {
    let field_style = text_style(Type::COMPOSER);
    let may_edit = editor.clone();
    let may_notify = editor.clone();
    let may_paste = editor.clone();
    let may_enter = editor.clone();
    text_input(&s.composer, field_style)
        .key("composer-input")
        .label("Prompt")
        .w_full()
        .min_w(0.0)
        .min_h(control::MEDIUM)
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
                || parts::popover_blocks_submit(state.composer_popover)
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
        })
}

fn draw_composer(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
    placeholder: &str,
    editor: &Rc<Editor>,
) -> El {
    let narrow = layout.is_phone() || crate::shell::session_beside(s);
    let look = if narrow {
        ComposerLook::Phone
    } else {
        ComposerLook::Run
    };
    let suggestions = s.slash_suggestions();

    let mut container = parts::composer_container();

    if !suggestions.is_empty() {
        let keys = editor.clone();
        let outside = editor.clone();
        container = parts::with_outside_press_dismiss(
            container.on_key_preview(
                move |state: &mut RuneShellState, event, tx| {
                    if !keys.active(state)
                        || state.composer.is_composing()
                        || event.mods != rune::Mods::default()
                    {
                        return false;
                    }
                    match event.key {
                        rune::Key::Escape => state.dismiss_slash_suggestions(),
                        rune::Key::Down | rune::Key::Up => {
                            let Some(key) = state.move_slash_selection(
                                event.key == rune::Key::Down,
                            ) else {
                                return false;
                            };
                            tx.scroll_into_view_in("slash-popover", key);
                            true
                        }
                        _ => false,
                    }
                },
            ),
            move |state| {
                if outside.active(state) {
                    state.dismiss_slash_suggestions();
                }
            },
        );
        let mut popover =
            parts::popover_box("slash-popover", Some(SLASH_POPOVER_MAX_H), t);
        let selected = s.selected_slash(suggestions.len());
        for (idx, cmd) in suggestions.into_iter().enumerate() {
            popover = popover.child(slash_option_row(
                editor,
                cmd,
                idx == selected,
                layout.is_phone(),
                t,
            ));
        }
        container = container.child(popover);
    }

    if s.composer_popover == ComposerPopover::Mention {
        let repo_names = parts::listed_repo_names(s);
        let editor_select = Rc::clone(editor);
        if let Some(picker) = parts::mention_picker_popover(
            "mention-popover",
            "mention-repo-",
            &repo_names,
            t,
            move |state, repo_name| {
                if editor_select.active(state) {
                    let next = parts::append_repo_mention(
                        &state.composer.text,
                        repo_name,
                    );
                    state.set_composer_text(next);
                    state.composer_popover.close();
                }
            },
        ) {
            container = container.child(picker);
        }
    }

    let field = draw_composer_field(s, placeholder, t, editor);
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
                    pieces::btn("×", BtnKind::Ghost, BtnSize::Small, t)
                        .key(format!("composer-attachment-remove-{idx}"))
                        .label(format!("Remove {}", image.label))
                        .focusable(true)
                        .on_press(editor.press(move |state| {
                            state.draft_media.remove(&remove_key, id);
                        })),
                );
            chips = chips.child(chip);
        }
        col().w_full().min_w(0.0).child(chips).child(field)
    };

    let sentence = s
        .run_choice()
        .map(|choice| {
            Phrase::Said(format!(
                "{} · {}",
                choice.model,
                choice.effort.label()
            ))
        })
        .into_iter()
        .collect();
    let editor_toggle = Rc::clone(editor);
    let hints = parts::composer_hints(
        true,
        "composer-mention-btn",
        "composer-slash-btn",
        t,
        move |state, popover| {
            if editor_toggle.active(state) {
                state.apply(ShellAction::ToggleComposerPopover(popover));
            }
        },
    );

    let btn_sz = if layout.is_phone() {
        BtnSize::Touch
    } else if narrow {
        BtnSize::Small
    } else {
        BtnSize::Base
    };
    let actions = vec![parts::submit_button(
        "composer-submit",
        "Send",
        btn_sz,
        t,
        editor.press(|state| state.apply(ShellAction::SubmitPrompt)),
    )];

    let shell = parts::composer_shell(
        parts::ComposerShellParts {
            input: input_area,
            sentence,
            hints,
            actions,
            look,
        },
        t,
    );

    if let Some(error) = s.slash_error {
        container = container.child(text(error).color(t.red).wrap());
    }
    container.child(shell)
}

fn run_composer_placeholder(
    live: bool,
    answer_placeholder: Option<&str>,
) -> &str {
    answer_placeholder.unwrap_or(if live {
        "Steer the run"
    } else {
        "Reply…"
    })
}

fn run_footer(
    s: &RuneShellState,
    at_run: &AtRun,
    editor: &Rc<Editor>,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let pad_x = if layout.is_phone() || crate::shell::session_beside(s) {
        sp(3.5)
    } else {
        sp(6.0)
    };
    let thread_w = size::THREAD.min(content_width(s, layout));
    let composer_bands =
        drawn_point(s, points::COMPOSER_BAND, at_run, thread_w);
    let answer_placeholder =
        contributions_by(s, points::COMPOSER_ANSWER, at_run)
            .into_iter()
            .next()
            .map(|(_, ans)| ans.placeholder);
    let replaced = drawn_point(s, points::COMPOSER, at_run, thread_w);
    let composer_inner = if !replaced.is_empty() {
        col().w_full().min_w(0.0).gap(sp(2.0)).children(replaced)
    } else {
        let placeholder = run_composer_placeholder(
            at_run.run.live,
            answer_placeholder.as_deref(),
        );
        draw_composer(s, layout, t, placeholder, editor)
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

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use heiko_ui_kit_rune::theme::Theme;
    use heiko_ui_state::route::Route;
    use rune::{Cx, El, Env, Runtime, col};

    use super::{Editor, run_composer_placeholder, slash_option_row};
    use crate::{
        shell::luau_root::ScreenScope,
        state::{RuneShellState, commands::Command},
    };

    #[test]
    fn run_composer_placeholder_uses_steer_only_while_live() {
        assert_eq!(run_composer_placeholder(true, None), "Steer the run");
        assert_eq!(run_composer_placeholder(false, None), "Reply…");
        assert_eq!(
            run_composer_placeholder(false, Some("Answer the prompt")),
            "Answer the prompt"
        );
    }

    #[test]
    fn slash_option_row_renders_command_name_and_optional_args() {
        fn view(state: &RuneShellState, _: &mut Cx<RuneShellState>) -> El {
            let t = Theme::heiko();
            let editor = Rc::new(Editor {
                screen: ScreenScope::new(
                    state,
                    Route::run_id("run-1"),
                    heiko_ui_plugin::sample::CEO,
                ),
                installation: 1,
                draft: "run-1".to_owned(),
            });
            col()
                .w_full()
                .child(slash_option_row(
                    &editor,
                    Command::for_test(
                        "/review",
                        "what to do",
                        "Review changes",
                    ),
                    true,
                    false,
                    &t,
                ))
                .child(slash_option_row(
                    &editor,
                    Command::for_test("/clear", "", "Clear the draft"),
                    false,
                    false,
                    &t,
                ))
                .child(slash_option_row(
                    &editor,
                    Command::for_test("deploy", "[env]", "Run deploy skill"),
                    false,
                    true,
                    &t,
                ))
        }

        let state = RuneShellState::new(800.0);
        let mut runtime =
            Runtime::new(state, view, (800.0, 300.0), Env::new(true, 1.0));
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);

        let elements = runtime.elements();
        let texts: Vec<&str> = elements
            .iter()
            .filter_map(|el| el.text.as_deref())
            .collect();
        assert!(texts.contains(&"/review"), "missing /review in {texts:?}");
        assert!(texts.contains(&"what to do"), "missing args in {texts:?}");
        assert!(
            texts.contains(&"Review changes"),
            "missing summary in {texts:?}"
        );
        assert!(texts.contains(&"/clear"), "missing /clear in {texts:?}");
        assert!(
            texts.contains(&"Clear the draft"),
            "missing summary in {texts:?}"
        );
        assert!(texts.contains(&"/deploy"), "missing /deploy in {texts:?}");
        assert!(texts.contains(&"[env]"), "missing [env] in {texts:?}");
    }
}
