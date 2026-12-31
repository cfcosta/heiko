//! Shared composer UI primitives and popover builders used by both the main
//! run composer and the sidebar `TeamChatComposer`.

use heiko_ui_kit_rune::{
    assets::{Icon, icon},
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{IconSize, Theme, Type, radius, size, sp, text_style},
};
use rune::{Cursor, El, ScrollSpec, col, row, text, tok};

use crate::{machines::ComposerPopover, state::RuneShellState};

/// Model choice row rendered inside a shared model picker popover.
pub(crate) struct ModelChoice {
    pub(crate) id: String,
    pub(crate) provider: Option<String>,
    pub(crate) active: bool,
}

/// Inputs assembled into `pieces::composer_shell`.
pub(crate) struct ComposerShellParts {
    pub(crate) input: El,
    pub(crate) sentence: Vec<Phrase>,
    pub(crate) hints: Vec<El>,
    pub(crate) actions: Vec<El>,
    pub(crate) look: ComposerLook,
}

pub(crate) fn composer_container() -> El {
    col().w_full().min_w(0.0).gap(sp(2.0))
}

pub(crate) fn popover_blocks_submit(popover: ComposerPopover) -> bool {
    popover.is_open() && popover != ComposerPopover::Slash
}

pub(crate) fn with_outside_press_dismiss(
    container: El,
    on_dismiss: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    container.on_any_press(move |state: &mut RuneShellState, _, p, _| {
        if p.x < 0.0 || p.y < 0.0 || p.x >= p.w || p.y >= p.h {
            on_dismiss(state);
        }
    })
}

/// Fits eight full slash rows (border + padding + 8 rows + 7 gaps) without
/// clipping the eighth row mid-line.
const SLASH_POPOVER_MAX_H: f32 = 268.0;

/// A menu of commands, which scrolls past eight.
pub(crate) fn slash_popover(key: &'static str, t: &Theme) -> El {
    popover_box(key, Some(SLASH_POPOVER_MAX_H), t)
}

pub(crate) fn with_popover_dismiss(
    container: El,
    on_escape: impl Fn(&mut RuneShellState) -> bool + 'static,
    on_outside: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    with_outside_press_dismiss(
        container.on_key_preview(
            move |state: &mut RuneShellState, event, _tx| {
                if event.mods == rune::Mods::default()
                    && event.key == rune::Key::Escape
                {
                    on_escape(state)
                } else {
                    false
                }
            },
        ),
        on_outside,
    )
}

pub(crate) fn popover_box(
    key: &'static str,
    max_h: Option<f32>,
    t: &Theme,
) -> El {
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

pub(crate) fn popover_option(
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState, &mut rune::Tx) + 'static,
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
        .on_press_tx(on_press);
    if active {
        item = item.fill(t.card);
    }
    item
}

pub(crate) fn model_picker_popover(
    popover_key: &'static str,
    option_key_prefix: &str,
    max_h: f32,
    models: impl IntoIterator<Item = ModelChoice>,
    t: &Theme,
    on_select: impl Fn(&mut RuneShellState, &str) + Clone + 'static,
) -> Option<El> {
    let models: Vec<ModelChoice> = models.into_iter().collect();
    if models.is_empty() {
        return None;
    }
    let mut picker = popover_box(popover_key, Some(max_h), t);
    for choice in models {
        let on_select = on_select.clone();
        let id = choice.id.clone();
        let mut option = popover_option(
            format!("{option_key_prefix}{}", choice.id),
            choice.id.clone(),
            choice.active,
            t,
            move |state, _| on_select(state, &id),
        )
        .child(
            text(&choice.id)
                .font(text_style(Type::CONTROL))
                .color(if choice.active { t.accent_text } else { t.text })
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
        if let Some(provider) = choice.provider {
            option = option.child(
                text(&provider)
                    .font(text_style(Type::CAPTION))
                    .color(t.muted)
                    .shrink_by(0.0),
            );
        }
        picker = picker.child(option);
    }
    Some(picker)
}

pub(crate) fn effort_picker_popover<T: Copy + 'static>(
    popover_key: &'static str,
    option_key_prefix: &str,
    options: impl IntoIterator<Item = (&'static str, bool, T)>,
    t: &Theme,
    on_select: impl Fn(&mut RuneShellState, T) + Clone + 'static,
) -> El {
    let mut picker = popover_box(popover_key, None, t);
    for (label, active, value) in options {
        let on_select = on_select.clone();
        picker = picker.child(
            popover_option(
                format!("{option_key_prefix}{label}"),
                label,
                active,
                t,
                move |state, _| on_select(state, value),
            )
            .child(
                text(label)
                    .font(text_style(Type::CONTROL))
                    .color(if active { t.accent_text } else { t.text }),
            ),
        );
    }
    picker
}

pub(crate) fn listed_repo_names(state: &RuneShellState) -> Vec<String> {
    state.with_workspace(|ws| {
        ws.synced
            .catalog
            .listed()
            .take(12)
            .map(|repo| repo.name.clone())
            .collect()
    })
}

pub(crate) fn append_repo_mention(current: &str, repo_name: &str) -> String {
    if current.ends_with('@') {
        format!("{current}{repo_name} ")
    } else if current.is_empty() {
        format!("@{repo_name} ")
    } else {
        format!("{current} @{repo_name} ")
    }
}

pub(crate) fn mention_picker_popover(
    popover_key: &'static str,
    option_key_prefix: &str,
    repo_names: &[String],
    t: &Theme,
    on_select: impl Fn(&mut RuneShellState, &str) + Clone + 'static,
) -> Option<El> {
    if repo_names.is_empty() {
        return None;
    }
    let mut picker = popover_box(popover_key, Some(200.0), t);
    for repo_name in repo_names {
        let on_select = on_select.clone();
        let name = repo_name.clone();
        let mention_label = format!("@{repo_name}");
        picker = picker.child(
            popover_option(
                format!("{option_key_prefix}{repo_name}"),
                repo_name.clone(),
                false,
                t,
                move |state, _| on_select(state, &name),
            )
            .child(
                text(mention_label)
                    .font(text_style(Type::CONTROL))
                    .color(t.text)
                    .truncate(),
            ),
        );
    }
    Some(picker)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn slash_option_row(
    key: impl Into<String>,
    name: &str,
    hint: Option<&str>,
    summary: &str,
    selected: bool,
    compact: bool,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState, &mut rune::Tx) + 'static,
) -> El {
    let display_name = if name.starts_with('/') {
        name.to_owned()
    } else {
        format!("/{name}")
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
    if let Some(hint) = hint
        .map(str::trim)
        .filter(|h| !h.is_empty() && *h != display_name)
    {
        lead = lead.child(
            text(hint.to_owned())
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .truncate()
                .shrink(),
        );
    }
    let summary_el = text(summary.to_owned())
        .font(text_style(Type::CAPTION))
        .color(t.muted)
        .truncate();
    let option = popover_option(key, display_name, selected, t, on_press);
    if compact {
        option.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(0.5))
                .child(lead.w_full())
                .child(summary_el.w_full()),
        )
    } else {
        option.child(lead).child(summary_el.grow(1.0).min_w(0.0))
    }
}

pub(crate) fn picker_word_button(
    key: &'static str,
    text_label: &str,
    aria_label: impl Into<String>,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    pieces::word(text_label, t)
        .key(key)
        .role("button")
        .label(aria_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(on_press)
}

pub(crate) fn hint_kbd_button(
    glyph: &'static str,
    key: &'static str,
    label: &'static str,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    pieces::kbd(glyph, t)
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(on_press)
}

pub(crate) fn composer_hints(
    include_mention: bool,
    mention_key: &'static str,
    slash_key: &'static str,
    t: &Theme,
    on_toggle: impl Fn(&mut RuneShellState, ComposerPopover) + Clone + 'static,
) -> Vec<El> {
    let mut hints = Vec::with_capacity(if include_mention { 2 } else { 1 });
    if include_mention {
        let on_mention = on_toggle.clone();
        hints.push(hint_kbd_button(
            "@",
            mention_key,
            "Mention",
            t,
            move |state| on_mention(state, ComposerPopover::Mention),
        ));
    }
    hints.push(hint_kbd_button(
        "/",
        slash_key,
        "Slash commands",
        t,
        move |state| on_toggle(state, ComposerPopover::Slash),
    ));
    hints
}

/// Sends what is written. `verb` is its name, or the words on it when it
/// does more than send.
pub(crate) fn submit_button(
    key: &'static str,
    verb: &str,
    size: BtnSize,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    let button = if verb == "Send" {
        send_arrow(size, t).label(verb).cursor(Cursor::Pointer)
    } else {
        pieces::btn_with(
            None,
            verb,
            Some(pieces::kbd_on("↵", t)),
            BtnKind::Primary,
            size,
            false,
            t,
        )
    };
    button
        .key(key)
        .focusable(true)
        .motion(tok::motion::SNAPPY)
        .on_press(on_press)
}

/// The square with an arrow at the end of a composer.
pub(crate) fn send_arrow(btn: BtnSize, t: &Theme) -> El {
    let side = if btn == BtnSize::Touch {
        size::ICON_BUTTON_TOUCH
    } else {
        size::BUTTON_SMALL
    };
    row()
        .role("button")
        .center()
        .shrink_by(0.0)
        .size(side, side)
        .radius(radius::CONTROL)
        .fill(t.accent)
        .hover_fill(t.primary_hover)
        .child(icon(Icon::Send, IconSize::BASE, t.roles.on_primary))
}

pub(crate) fn composer_shell(parts: ComposerShellParts, t: &Theme) -> El {
    let sentence = pieces::with_sentence(parts.sentence, t);
    pieces::composer_shell(
        parts.input,
        sentence,
        parts.hints,
        parts.actions,
        parts.look,
        t,
    )
    .mt(0.0)
    .mb(0.0)
}

#[cfg(test)]
mod tests {
    use super::append_repo_mention;

    #[test]
    fn append_repo_mention_handles_empty_trailing_at_and_existing_text() {
        assert_eq!(append_repo_mention("", "heiko"), "@heiko ");
        assert_eq!(append_repo_mention("@", "heiko"), "@heiko ");
        assert_eq!(append_repo_mention("check @", "heiko"), "check @heiko ");
        assert_eq!(append_repo_mention("check", "heiko"), "check @heiko ");
    }
}
