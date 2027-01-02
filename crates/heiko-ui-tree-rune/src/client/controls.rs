use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    RecordId,
    binding::Handle,
    plan::{
        BindingRef,
        ButtonVariant,
        GraphTone,
        Node,
        NodeKey,
        Spacing,
        Style,
        Surface,
    },
};
use heiko_ui_data::{
    identity,
    theme::{IconSize, Type, Weight, radius, size},
};
use heiko_ui_kit_rune::{
    assets::{Icon, icon as kit_icon},
    pieces,
    theme::Theme,
};
use rune::{Cursor, El, col, el, row, spacer};

use super::{
    Chrome,
    Draw,
    InputView,
    ShortcutHint,
    control_id,
    graph::graph_tone,
    marks::{draw_icon, named_icon, named_mark},
};
use crate::style::{
    sp,
    text_styled,
    text_styled_weighted,
    text_wrapped,
    to_rune_color,
    tone_color,
};

impl<S: 'static, T: Eq> Draw<'_, S, T> {
    pub(super) fn render_input(
        &self,
        key: &NodeKey,
        label: &str,
        placeholder: Option<&str>,
        submit: Option<BindingRef>,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let submit = &submit;
        let mut field_el = input(key, label).ok_or_else(|| {
            "client text field has no native binding".to_owned()
        })?;
        if let Some(placeholder) = placeholder {
            field_el = field_el.placeholder(
                placeholder.to_owned(),
                to_rune_color(palette.dim),
            );
        }
        if let Some(binding) = submit {
            let (_, handle) = self.control(*binding, key, None, controls)?;
            let press = Rc::clone(&self.on_press);
            field_el = field_el.on_submit(move |state: &mut S, tx| {
                press(state, handle, tx);
            });
        }
        Ok(field_el)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_disclosure(
        &self,
        key: &NodeKey,
        title: &str,
        open: bool,
        toggle: BindingRef,
        children: &[Node],
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let open = &open;
        let toggle = &toggle;
        let is_open = self.is_open.and_then(|f| f(key)).unwrap_or(*open);
        let label = if title.trim().is_empty() {
            "Details".to_owned()
        } else {
            title.to_owned()
        };
        let toggle_style = Style {
            variant: Some(ButtonVariant::Ghost),
            icon: Some(if is_open { "down" } else { "chevron" }.to_owned()),
            selected: Some(is_open),
            ..Default::default()
        };
        let header = self.node(
            &Node::Styled {
                style: toggle_style,
                content: Box::new(Node::Button {
                    key: key.clone(),
                    label,
                    binding: *toggle,
                }),
            },
            chrome,
            controls,
            input,
            shortcuts,
        )?;
        let mut container = col()
            .key(format!("disclosure-wrap-{}", key.0))
            .w_full()
            .min_w(0.0)
            .gap(sp(1.5))
            .child(if chrome == Chrome::Rail {
                header
            } else {
                header.self_start()
            });
        if is_open && !children.is_empty() {
            let body = self.layout_stack(
                &Style {
                    surface: Some(Surface::Inset),
                    spacing: Some(Spacing::Small),
                    ..Default::default()
                },
                chrome,
                children,
                controls,
                input,
                shortcuts,
            )?;
            container = container.child(body);
        }
        Ok(container)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_drawer(
        &self,
        key: &NodeKey,
        trigger: &str,
        title: &str,
        trigger_variant: Option<ButtonVariant>,
        toggle: BindingRef,
        children: &[Node],
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let trigger_variant = &trigger_variant;
        let toggle = &toggle;
        let is_open = self.is_open.and_then(|f| f(key)).unwrap_or(false);
        let trigger_label = if trigger.trim().is_empty() {
            "Open".to_owned()
        } else {
            trigger.to_owned()
        };
        let trigger_style = Style {
            variant: *trigger_variant,
            selected: Some(is_open),
            ..Default::default()
        };
        let trigger_btn = self.node(
            &Node::Styled {
                style: trigger_style,
                content: Box::new(Node::Button {
                    key: key.clone(),
                    label: trigger_label,
                    binding: *toggle,
                }),
            },
            chrome,
            controls,
            input,
            shortcuts,
        )?;
        let mut container = col()
            .key(format!("drawer-wrap-{}", key.0))
            .w_full()
            .min_w(0.0)
            .gap(sp(1.5))
            .child(trigger_btn);
        if is_open {
            let local = self.bindings.get(toggle).ok_or_else(|| {
                "client control has no matching binding".to_owned()
            })?;
            let handle =
                self.registry.handle(self.mount, local).ok_or_else(|| {
                    "client control belongs to an inactive mount".to_owned()
                })?;
            let control_key = format!("drawer-{}", key.0);
            let on_press = self.on_press.clone();
            let close_btn = el()
                .key(format!("{control_key}-close"))
                .role("button")
                .label("Close")
                .px(sp(2.0))
                .py(sp(1.0))
                .radius(radius::CONTROL)
                .focusable(true)
                .press_on_return()
                .hover_fill(to_rune_color(palette.raised))
                .cursor(Cursor::Pointer)
                .on_press_tx::<S>(move |s, tx| {
                    (on_press)(s, handle, tx);
                })
                .child(text_styled(
                    "Close",
                    Type::CAPTION,
                    to_rune_color(palette.text_soft),
                ));
            let heading = text_styled_weighted(
                title.to_owned(),
                Type::HEADING,
                Weight::SEMIBOLD,
                to_rune_color(palette.bright),
            );
            let header = row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .child(heading)
                .child(spacer())
                .child(close_btn);
            let mut sheet = col()
                .key(format!("{control_key}-sheet"))
                .w_full()
                .min_w(0.0)
                .fill(to_rune_color(palette.card))
                .border(size::LINE, to_rune_color(palette.border))
                .radius(radius::CARD)
                .px(sp(3.0))
                .py(sp(3.0))
                .gap(sp(2.0))
                .child(header);
            if !children.is_empty() {
                let body = self.layout_stack(
                    &Style {
                        spacing: Some(Spacing::Small),
                        ..Default::default()
                    },
                    chrome,
                    children,
                    controls,
                    input,
                    shortcuts,
                )?;
                sheet = sheet
                    .child(
                        rune::rule(size::LINE, to_rune_color(palette.hairline))
                            .w_full(),
                    )
                    .child(body);
            }
            container = container.child(sheet);
        }
        Ok(container)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_button(
        &self,
        key: &NodeKey,
        label: &String,
        binding: BindingRef,
        style: &Style,
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let binding = &binding;
        let tint = |quiet| {
            style
                .tone
                .map(|tone| tone_color(graph_tone(tone), quiet, palette))
        };
        let disabled = style.disabled == Some(true);
        let (id, handle) = if disabled {
            (
                format!("client-disabled-{:?}-{}", self.mount, binding.0),
                None,
            )
        } else {
            let (id, handle) = self.control(*binding, key, None, controls)?;
            (id, Some(handle))
        };
        let theme = Theme::heiko();
        let selected = style.selected == Some(true);
        let variant = style.variant;
        let is_primary = !disabled
            && (variant == Some(ButtonVariant::Primary)
                || (variant.is_none() && style.tone == Some(GraphTone::Info)));
        let is_danger = !disabled
            && (variant == Some(ButtonVariant::Danger)
                || (variant.is_none() && style.tone == Some(GraphTone::Bad)));
        let is_chip = variant == Some(ButtonVariant::Chip);
        let is_tab = variant == Some(ButtonVariant::Tab);
        // A tab in a crowded strip gives up its label's end first.
        let growing_tab = is_tab && style.grow == Some(true);
        let is_secondary = variant == Some(ButtonVariant::Secondary);
        let is_ghost = variant == Some(ButtonVariant::Ghost);
        let is_segment = variant == Some(ButtonVariant::Segment);
        let is_pill = variant == Some(ButtonVariant::Pill);
        let is_check = variant == Some(ButtonVariant::Check);
        let is_switch = variant == Some(ButtonVariant::Switch);
        let is_icon = variant == Some(ButtonVariant::Icon);
        let quiet = to_rune_color(if disabled {
            palette.muted
        } else if is_primary {
            self.primary_ink()
        } else if selected {
            palette.bright
        } else if is_danger {
            palette.red
        } else if matches!(chrome, Chrome::Header | Chrome::Footer)
            || chrome == Chrome::Tabs
            || chrome == Chrome::Rail
            || is_ghost
            || is_tab
        {
            palette.text_soft
        } else {
            palette.text
        });
        let ink = if disabled || is_primary || is_danger {
            quiet
        } else {
            tint(quiet).unwrap_or(quiet)
        };
        let leading_mark = style.mark.as_deref().and_then(|name| {
            named_mark(
                name,
                if chrome == Chrome::Tabs { 16.0 } else { 18.0 },
                &theme,
            )
        });
        let leading_icon =
            style.icon.as_deref().and_then(named_icon).map(|glyph| {
                let icon_ink = if chrome == Chrome::Footer && selected {
                    to_rune_color(palette.accent_text)
                } else if is_primary {
                    ink
                } else {
                    to_rune_color(if selected {
                        palette.bright
                    } else {
                        palette.dim
                    })
                };
                let icon_sz = if chrome == Chrome::Footer {
                    IconSize::XLARGE
                } else {
                    IconSize::BASE
                };
                draw_icon(glyph, icon_sz, icon_ink, palette, is_primary)
            });
        let trailing_badge = style
            .badge
            .as_deref()
            .map(|count| pieces::count(count, &theme));
        let trailing_kbd =
            style.kbd.as_deref().map(|keys| pieces::kbd(keys, &theme));
        let label_ty = if is_pill || is_segment || chrome == Chrome::ListRow {
            Type::LABEL
        } else {
            Type::CONTROL
        };
        let label_text = if is_ghost
            && matches!(chrome, Chrome::Main | Chrome::MainAligned)
        {
            let t = text_wrapped(label.clone(), Type::CONTROL, ink);
            if style.grow == Some(true) {
                t.w_full().min_w(0.0)
            } else {
                t
            }
        } else if is_primary {
            text_styled_weighted(label.clone(), label_ty, Weight::SEMIBOLD, ink)
                .truncate()
        } else {
            let t = text_styled(label.clone(), label_ty, ink).truncate();
            if chrome == Chrome::Tabs {
                t.shrink().min_w(0.0)
            } else {
                t
            }
        };
        let body = if is_chip {
            pieces::face(label, false, size::SQUARE)
        } else if is_check {
            let check_box = if selected {
                row()
                    .center()
                    .size(16.0, 16.0)
                    .radius(radius::SMALL)
                    .fill(to_rune_color(palette.accent))
                    .child(kit_icon(
                        Icon::Check,
                        IconSize::SMALL,
                        to_rune_color(palette.bright),
                    ))
            } else {
                row()
                    .center()
                    .size(16.0, 16.0)
                    .radius(radius::SMALL)
                    .border(size::LINE, to_rune_color(palette.border_strong))
            };
            row()
                .center_y()
                .gap(sp(2.0))
                .min_w(0.0)
                .child(check_box)
                .child(label_text)
        } else if is_switch {
            let track = row()
                .size(size::SWITCH_W, size::SWITCH_H)
                .center_y()
                .px(sp(0.5))
                .radius(radius::CONTROL)
                .fill(to_rune_color(if selected {
                    palette.accent
                } else {
                    palette.raised
                }))
                .border(
                    size::LINE,
                    to_rune_color(if selected {
                        palette.accent
                    } else {
                        palette.border_strong
                    }),
                )
                .child(
                    el().size(size::SWITCH_THUMB, size::SWITCH_THUMB)
                        .radius(radius::KEY)
                        .fill(to_rune_color(if selected {
                            palette.bright
                        } else {
                            palette.dim
                        })),
                );
            let track = if selected {
                track.justify_end()
            } else {
                track.justify_start()
            };
            if label.is_empty() {
                track
            } else {
                let line = row()
                    .center_y()
                    .gap(sp(2.0))
                    .min_w(0.0)
                    .child(track.shrink_by(0.0));
                if self.compact {
                    let label = text_wrapped(label.clone(), label_ty, ink);
                    line.w_full().child(label.grow(1.0).w(0.0))
                } else {
                    line.child(label_text)
                }
            }
        } else if chrome == Chrome::Footer
            && self.compact
            && leading_icon.is_some()
        {
            let mut icon_row = row().center().gap(sp(1.0));
            if let Some(ic) = leading_icon {
                icon_row = icon_row.child(ic);
            }
            if let Some(bg) = trailing_badge {
                icon_row = icon_row.child(bg);
            }
            col().center().gap(sp(0.75)).child(icon_row).child(
                text_styled(
                    label.clone(),
                    Type::CAPTION,
                    if selected {
                        to_rune_color(palette.bright)
                    } else {
                        to_rune_color(palette.text_soft)
                    },
                )
                .truncate(),
            )
        } else if leading_mark.is_some()
            || leading_icon.is_some()
            || trailing_badge.is_some()
            || trailing_kbd.is_some()
        {
            let mut content = row().center_y().gap(sp(2.0)).min_w(0.0);
            if (chrome == Chrome::Rail && !is_icon) || growing_tab {
                content = content.w_full();
            } else if chrome == Chrome::Tabs {
                content = content.shrink();
            }
            if let Some(mark) = leading_mark {
                content = content.child(mark);
            }
            if let Some(ic) = leading_icon {
                content = content.child(ic);
            }
            if !label.is_empty() && !is_icon {
                content = content.child(label_text);
            }
            if chrome == Chrome::Rail
                && (trailing_badge.is_some() || trailing_kbd.is_some())
            {
                content = content.child(spacer());
            }
            if let Some(bg) = trailing_badge {
                content = content.child(bg);
            }
            if let Some(k) = trailing_kbd {
                content = content.child(k);
            }
            content
        } else {
            label_text
        };

        let mut button = el()
            .key(id)
            .role(if is_switch { "switch" } else { "button" })
            .label(style.accessible_name.as_ref().unwrap_or(label).clone())
            .min_w(0.0)
            .child(body);

        if !is_chip {
            button = button.min_h(if self.compact {
                size::BUTTON_TOUCH
            } else {
                size::BUTTON
            });
        }

        if is_chip {
            button = button.center().shrink_by(0.0).radius(radius::TAG);
        } else if is_icon {
            let side = if self.compact {
                size::ICON_BUTTON_TOUCH
            } else {
                size::BUTTON
            };
            button = button
                .center()
                .size(side, side)
                .shrink_by(0.0)
                .radius(radius::CONTROL);
            if selected {
                button = button.fill(to_rune_color(palette.raised));
            }
        } else if is_primary {
            button = button
                .px(sp(3.0))
                .center()
                .shrink_by(0.0)
                .radius(radius::CONTROL)
                .fill(to_rune_color(palette.accent))
                .border(size::LINE, to_rune_color(palette.accent));
        } else if is_danger {
            button = button
                .px(sp(3.0))
                .center()
                .shrink_by(0.0)
                .radius(radius::CONTROL)
                .fill(to_rune_color(palette.danger_surface))
                .border(size::LINE, to_rune_color(palette.red_border));
        } else if is_secondary {
            button = button
                .px(sp(3.0))
                .center()
                .shrink_by(0.0)
                .radius(radius::CONTROL)
                .fill(to_rune_color(palette.card))
                .border(size::LINE, to_rune_color(palette.border_strong));
        } else if is_tab {
            let b = button
                .px(sp(2.5))
                .min_h(if self.compact {
                    size::TAB_TOUCH
                } else {
                    size::TAB
                })
                .radius(radius::CONTROL);
            let b = if growing_tab {
                b.center_y().justify_start()
            } else {
                b.center().shrink_by(0.0)
            };
            button = if selected {
                b.fill(to_rune_color(palette.raised))
            } else {
                b
            };
        } else if is_segment {
            let b = button
                .px(sp(2.5))
                .min_h(size::BUTTON_SMALL)
                .center()
                .shrink_by(0.0)
                .radius(radius::SMALL);
            button = if selected {
                b.fill(to_rune_color(palette.raised))
            } else {
                b
            };
        } else if is_pill {
            button = button
                .px(sp(2.0))
                .min_h(size::PILL_TABLE)
                .center()
                .shrink_by(0.0)
                .radius(radius::SMALL)
                .fill(to_rune_color(if selected {
                    palette.raised
                } else {
                    palette.card
                }))
                .border(size::LINE, to_rune_color(palette.border));
        } else if is_check || is_switch {
            button = button
                .px(sp(1.5))
                .center_y()
                .justify_start()
                .radius(radius::CONTROL);
        } else if is_ghost {
            if style.grow == Some(true) {
                button = button
                    .px(sp(if selected { 1.5 } else { 0.0 }))
                    .center_y()
                    .justify_start()
                    .grow(1.0)
                    .w(0.0)
                    .min_w(0.0)
                    .radius(radius::CONTROL);
            } else {
                // A link lines up with the text around it.
                let link = style.tone == Some(GraphTone::Info);
                button = button
                    .px(sp(if link { 0.0 } else { 2.0 }))
                    .center()
                    .shrink_by(0.0)
                    .radius(radius::CONTROL);
            }
            if selected {
                button = button.fill(to_rune_color(palette.raised));
            }
        } else {
            button = match chrome {
                Chrome::Tabs => button
                    .px(sp(1.0))
                    .shrink()
                    .min_h(size::BUTTON_SMALL)
                    .center_y()
                    .radius(radius::CONTROL),
                Chrome::Rail => {
                    let b = button
                        .min_h(if self.compact {
                            size::BUTTON_TOUCH
                        } else {
                            size::ROW
                        })
                        .px(sp(2.0))
                        .center_y()
                        .justify_start()
                        .radius(radius::CONTROL);
                    if selected {
                        b.fill(to_rune_color(palette.raised))
                    } else {
                        b
                    }
                }
                Chrome::Footer => {
                    let mut b =
                        button.px(sp(2.0)).center().radius(radius::CONTROL);
                    if self.compact {
                        b = b.grow(1.0);
                    }
                    if selected {
                        b.fill(to_rune_color(palette.raised))
                    } else {
                        b
                    }
                }
                Chrome::Header => {
                    let b = button
                        .px(sp(2.5))
                        .center()
                        .shrink_by(0.0)
                        .radius(radius::CONTROL);
                    if selected {
                        b.fill(to_rune_color(palette.raised))
                    } else {
                        b
                    }
                }
                Chrome::ListRow => {
                    let b = button
                        .px(sp(1.0))
                        .min_h(size::BUTTON_SMALL)
                        .center_y()
                        .justify_start()
                        .radius(radius::CONTROL);
                    if selected {
                        b.fill(to_rune_color(palette.raised))
                    } else {
                        b
                    }
                }
                Chrome::Main | Chrome::MainAligned => button
                    .px(sp(3.0))
                    .max_w(self.width)
                    .center()
                    .radius(radius::CONTROL)
                    .fill(to_rune_color(if selected {
                        palette.raised
                    } else {
                        palette.card
                    }))
                    .border(
                        size::LINE,
                        to_rune_color(if selected {
                            palette.accent_border
                        } else {
                            palette.border_strong
                        }),
                    ),
            };
        }

        if let Some(selected) = style.selected {
            button = button.checked(selected).focus_selected(selected);
        }
        if let Some(handle) = handle {
            if self.preserve_focus.is_some_and(|test| test(handle)) {
                button =
                    button.keyboard_focus_only().preserve_focus_on_press(true);
            }
            let hover = to_rune_color(if is_primary {
                palette.primary_hover
            } else if is_danger {
                palette.red_soft
            } else {
                palette.raised
            });
            let press = Rc::clone(&self.on_press);
            button = with_shortcut(
                button
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .hover_fill(hover)
                    .on_press_tx::<S>(move |state, tx| {
                        press(state, handle, tx)
                    }),
                shortcuts(handle),
            );
        } else {
            button = button.disabled(true).opacity(0.45);
        }
        if style.grow == Some(true) {
            button = button.grow(1.0).w(0.0).min_w(0.0);
        }
        Ok(button)
    }

    /// Writing on the accent: dark on a light one.
    fn primary_ink(&self) -> heiko_ui_data::theme::Color {
        let fill = self.palette.accent;
        let light = u32::from(fill.red()) * 3
            + u32::from(fill.green()) * 6
            + u32::from(fill.blue());
        if light > 1500 {
            identity::INK
        } else {
            self.palette.bright
        }
    }

    /// The whole of `content` takes a press. The writing in another field
    /// keeps the keyboard.
    pub(super) fn render_press(
        &self,
        press: &Node,
        selected: bool,
        content: &Node,
        content_el: El,
        controls: &mut BTreeMap<String, Handle>,
    ) -> Result<El, String> {
        let Node::Button {
            key,
            label,
            binding,
        } = press
        else {
            return Err("content is pressed through a button".to_owned());
        };
        let palette = self.palette;
        let (id, handle) = self.control(*binding, key, None, controls)?;
        let on_press = Rc::clone(&self.on_press);
        let mut area = col()
            .key(id)
            .role("button")
            .label(label.clone())
            .min_w(0.0)
            .focusable(true)
            .keyboard_focus_only()
            .preserve_focus_on_press(true)
            .press_on_return()
            .checked(selected)
            .cursor(Cursor::Pointer)
            .radius(radius::BOX)
            .on_press_tx::<S>(move |state, tx| on_press(state, handle, tx));
        let framed = matches!(
            content,
            Node::Styled { style, .. }
                if style.surface.is_some_and(|s| s != Surface::None)
        );
        if framed {
            // The line of a selected frame goes around the frame's own.
            area = area.w_full().px(size::LINE).py(size::LINE).grow(1.0);
        } else {
            area = area
                .mx(-sp(2.0))
                .my(-sp(1.0))
                .px(sp(2.0))
                .py(sp(1.0))
                .self_stretch()
                .hover_fill(to_rune_color(palette.card));
        }
        if selected {
            area = area.border(size::LINE, to_rune_color(palette.accent));
        }
        // A frame that is as high as its neighbours has its surface all over.
        Ok(area.child(if framed {
            content_el.grow(1.0)
        } else {
            content_el
        }))
    }

    pub(super) fn control(
        &self,
        binding: BindingRef,
        key: &NodeKey,
        entity: Option<&RecordId>,
        controls: &mut BTreeMap<String, Handle>,
    ) -> Result<(String, Handle), String> {
        let local = self
            .bindings
            .get(&binding)
            .filter(|local| {
                &local.key == key
                    && entity.is_none_or(|id| local.entity.as_ref() == Some(id))
            })
            .ok_or_else(|| {
                "client control has no matching binding".to_owned()
            })?;
        let identity = self
            .registry
            .control_key(self.mount, local)
            .ok_or_else(|| {
                "client control belongs to an inactive mount".to_owned()
            })?;
        let handle = self
            .registry
            .handle(self.mount, local)
            .expect("live control");
        let id = control_id(&identity);
        if controls.insert(id.clone(), handle).is_some() {
            return Err("client frame repeats a native control".to_owned());
        }
        Ok((id, handle))
    }
}

pub(super) fn with_shortcut(element: El, hint: Option<String>) -> El {
    match hint {
        Some(hint) => element.shortcut_hint(hint),
        None => element,
    }
}
