//! Native composer and run footer mounted by Luau new-run, inbox, and transcript slices.

pub(crate) mod media;

use std::rc::Rc;

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{Theme, Type, control, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtRun};
use heiko_ui_state::{
    route::Route,
    workspace::headless::{ComposerTarget, HeadlessWorkspace},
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
    state::{RuneShellState, ShellAction, ShellLayout, commands::Command},
};

fn composer_model_name(s: &RuneShellState) -> String {
    s.with_workspace(|ws| {
        ws.synced.catalog.models.composer_option().map_or_else(
            || "Choose model".to_owned(),
            |option| option.id.clone(),
        )
    })
}

pub(crate) const SLOT: &str = "composer";

#[derive(PartialEq)]
enum Placement {
    NewRun,
    Run(Box<AtRun>),
    Inbox,
}

/// A frame offers a composer only with a concrete submission target.
/// The root can place that editor once, or omit it.
#[derive(PartialEq)]
pub(crate) struct Slot {
    placement: Placement,
    screen: ScreenScope,
    draft: String,
}

impl Slot {
    pub(crate) fn capture(
        state: &RuneShellState,
        preview: Option<&heiko_agent::tool::RunId>,
    ) -> Option<Self> {
        state.with_workspace(|ws| {
            let placement = match ws.composer_target()? {
                ComposerTarget::NewRun => Placement::NewRun,
                ComposerTarget::Reply(run)
                    if matches!(ws.route(), Route::Run(_)) =>
                {
                    Placement::Run(Box::new(AtRun { run: run.info() }))
                }
                ComposerTarget::Reply(run) if Some(&run.id) == preview => {
                    Placement::Inbox
                }
                ComposerTarget::Reply(_) => return None,
            };
            Some(Self {
                placement,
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
        match &self.placement {
            Placement::NewRun => {
                draw_composer(state, layout, theme, Composer::NewRun, &editor)
            }
            Placement::Run(run) => {
                run_footer(state, run, &editor, layout, theme)
            }
            Placement::Inbox => {
                draw_composer(state, layout, theme, Composer::Inbox, &editor)
            }
        }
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

enum Composer<'a> {
    NewRun,
    Chat(&'a str),
    Inbox,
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
    let display_name = if cmd.name.starts_with('/') {
        cmd.name.clone()
    } else {
        format!("/{}", cmd.name)
    };
    let mut lead = row()
        .min_w(0.0)
        .center_y()
        .gap(sp(1.5))
        .shrink_by(0.0)
        .child(
            text(display_name.clone())
                .font(text_style(Type::TOOL))
                .color(t.accent_text)
                .truncate()
                .shrink_by(0.0),
        );
    let hint = cmd.hint.trim();
    if !hint.is_empty() && hint != display_name {
        lead = lead.child(
            text(hint.to_owned())
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .truncate()
                .shrink(),
        );
    }
    let cmd_key = cmd.key();
    let summary = text(cmd.summary)
        .font(text_style(Type::CAPTION))
        .color(t.muted)
        .truncate();
    let option = popover_option(
        editor,
        cmd_key,
        display_name,
        selected,
        t,
        move |state| state.select_slash(&choice),
    );
    if compact {
        option.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(0.5))
                .child(lead.w_full())
                .child(summary.w_full()),
        )
    } else {
        option.child(lead).child(summary.grow(1.0).min_w(0.0))
    }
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

// A missing repository still binds its draft until the person chooses again.
struct UnavailableCheckout;

fn checkout_label(
    ws: &HeadlessWorkspace,
) -> Result<Option<&str>, UnavailableCheckout> {
    let mut listed = ws.synced.catalog.listed();
    match ws.new_run_checkout() {
        Some(id) => listed
            .find(|repo| &repo.id == id)
            .map(|repo| Some(repo.name.as_str()))
            .ok_or(UnavailableCheckout),
        None => Ok(listed.next().map(|_| "no checkout")),
    }
}

pub(crate) fn checkout_unavailable(ws: &HeadlessWorkspace) -> bool {
    ws.route() == &Route::NewRun && checkout_label(ws).is_err()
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
            let (picked, owner) = s.with_workspace(|ws| {
                (ws.new_run_issue().map(str::to_owned), ws.owner)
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
            for (_, book) in contributions_by(s, points::ISSUES, &owner) {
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
    let mut field = text_input(&s.composer, field_style)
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

    if is_new {
        field = field.autofocus();
    }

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
        Composer::Inbox => (
            "Or answer in your own words",
            if layout.is_phone() {
                ComposerLook::Phone
            } else {
                ComposerLook::Run
            },
        ),
    };
    let suggestions = s.slash_suggestions();
    let is_new = look == ComposerLook::New;
    let assigned = s.inbox_choice();
    let has_speed_picker =
        assigned.is_none() && s.composer_speeds().count() > 1;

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
        let mut popover =
            popover_box("slash-popover", Some(SLASH_POPOVER_MAX_H), t);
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

    if assigned.is_none() && s.composer_popover == ComposerPopover::Model {
        let models: Vec<(String, String, bool)> = s.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let active_model = catalog.models.composer_option();
            catalog
                .models
                .choices()
                .map(|option| {
                    let provider =
                        catalog.models.provider_label_for(&option.id);
                    let provider = if provider.is_empty() {
                        option.provider.clone()
                    } else {
                        provider.to_owned()
                    };
                    (option.id.clone(), provider, Some(option) == active_model)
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

    if assigned.is_none() && s.composer_popover == ComposerPopover::Effort {
        let mut picker = popover_box("effort-picker-popover", None, t);
        let efforts = s.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let choice = catalog.models.composer_choice();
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

    let mut sentence = Vec::new();
    let unavailable = if is_new {
        let (issue, checkout) = s.with_workspace(|ws| {
            (
                ws.new_run_issue().unwrap_or("no issue").to_owned(),
                checkout_label(ws).map(|label| label.map(str::to_owned)),
            )
        });
        let unavailable = checkout.is_err();
        if let Some(label) =
            checkout.unwrap_or_else(|_| Some("unavailable checkout".to_owned()))
        {
            sentence.push(Phrase::Said("in".to_owned()));
            sentence.push(Phrase::Word(picker_word_btn(
                editor,
                "composer-checkout-picker",
                &crate::shell::luau_root::display_capped(&label, 28),
                label,
                ComposerPopover::Checkout,
                t,
            )));
        } else if s.active_owner().agent().is_some() {
            sentence.push(Phrase::Said("No checkout".to_owned()));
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
        unavailable
    } else {
        false
    };
    if let Some(choice) = assigned {
        sentence.push(Phrase::Said(format!(
            "with {} · {}",
            choice.model,
            choice.effort.label()
        )));
    } else {
        let model = composer_model_name(s);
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
        sentence.extend([
            Phrase::Said("with".to_owned()),
            Phrase::Word(model_btn),
            Phrase::Word(effort_btn),
        ]);
    }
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
    if is_new {
        let save = s.composer_save();
        let pending = save.is_some_and(|save| save.pending());
        let label = if pending {
            "Saving…"
        } else if save.is_some() {
            "Retry save"
        } else {
            "Save for later"
        };
        let (save_kind, save_size) = if layout.is_phone() {
            (BtnKind::Ghost, BtnSize::Small)
        } else {
            (BtnKind::Secondary, BtnSize::Base)
        };
        let save_button = if pending {
            pieces::btn_disabled(label, save_kind, save_size, t)
        } else {
            pieces::btn(label, save_kind, save_size, t)
                .focusable(true)
                .on_press(
                    editor
                        .press(|state| state.apply(ShellAction::SaveForLater)),
                )
        };
        actions.push(save_button.key("composer-save-later"));
    }
    let verb = if unavailable {
        "Choose"
    } else if is_new {
        "Start"
    } else {
        "Send"
    };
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
        .on_press(editor.press(|state| state.apply(ShellAction::SubmitPrompt))),
    );

    let shell =
        pieces::composer_shell(input_area, sentence, hints, actions, look, t)
            .mt(0.0)
            .mb(0.0);

    if is_new
        && let Some(save) = s.composer_save()
        && let Some(error) = save.error()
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
    if unavailable {
        container = container.child(
            text("Checkout unavailable. Choose another repository or select No checkout.")
                .color(t.red)
                .wrap(),
        );
    }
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
    let pad_x = if layout.is_phone() { sp(3.5) } else { sp(6.0) };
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
        draw_composer(s, layout, t, Composer::Chat(placeholder), editor)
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
    use heiko_ui_plugin::OwnerId;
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
                    Route::NewRun,
                    OwnerId::Personal,
                ),
                installation: 1,
                draft: "new-run".to_owned(),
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
