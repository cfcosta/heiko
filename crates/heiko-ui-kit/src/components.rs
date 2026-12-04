//! The components screens are built from. Each takes its look from the
//! design tokens in [`crate::theme`], so a component looks the same
//! wherever it is used, and changing it here changes it everywhere.
//!
//! The look is calm and dense (ADR 0075): a blue-black ground, one
//! rounded panel that holds the content, thin borders, and color kept
//! for meaning. A state is a rounded square icon ([`mark`]), a count is
//! a badge ([`badge`]), a measure is a row of bars ([`bars`]), and words
//! stay where they are data.
//!
//! The pieces of the boards are in [`crate::pieces`], and reached from
//! here. The functions in this file are the ones screens already call;
//! they draw in the same look.
//!
//! Components return plain elements; callers add ids, clicks and layout.

use gpui::{
    AnyElement,
    Div,
    Entity,
    Hsla,
    IntoElement,
    Rems,
    SharedString,
    Stateful,
    Svg,
    div,
    prelude::*,
    relative,
    rems,
    svg,
};

pub use crate::{assets::State, pieces::*};
use crate::{
    assets::{Brand, Icon},
    input::TextInput,
    theme::{
        Design,
        IconSize,
        Theme,
        Tone,
        Type,
        control,
        radius,
        shadow,
        size,
        sp,
        weight,
    },
};

// Surfaces.

/// Which side of the window a piece of chrome sits on: the side its
/// border faces away from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// The title bar: its border is under it.
    Top,
    /// The status bar: its border is over it.
    Bottom,
    /// The sidebar: its border is on its right.
    Left,
    /// The inspector: its border is on its left.
    Right,
}

/// How surfaces are told apart, for any element: a step of the ground's
/// own color, a thin border and a small radius. The one shadow is the
/// soft one under what floats.
pub trait Material: Styled + Sized {
    /// What floats over the rest: menus, popovers, dialogs. The raised
    /// fill in a thin border, rounded.
    fn raised(self, t: &Theme) -> Self {
        self.bg(t.raised)
            .border_1()
            .border_color(t.border_strong)
            .rounded(radius::LARGE)
    }

    /// A field: text fields and the terminal. The card's fill in a thin
    /// border.
    fn well(self, t: &Theme) -> Self {
        self.bg(t.card)
            .border_1()
            .border_color(t.border_strong)
            .rounded(radius::BOX)
    }

    /// The selected one of a set of options: the raised fill.
    fn key(self, t: &Theme) -> Self {
        self.bg(t.raised)
            .border_1()
            .border_color(t.border_strong)
            .rounded(radius::CONTROL)
    }

    /// A flat block in the primary color: a checked box, a switch that
    /// is on.
    fn accent_key(self, t: &Theme) -> Self {
        self.bg(t.roles.primary)
    }

    /// The primary fill with its text color, rounded as a control. `_by`
    /// was the depth of the old look's offset; nothing is offset now.
    fn printed(self, _by: f32, t: &Theme) -> Self {
        self.bg(t.roles.primary)
            .text_color(t.roles.on_primary)
            .rounded(radius::CONTROL)
    }

    /// The selected row of a list.
    fn pressed(self, t: &Theme) -> Self {
        self.bg(t.selected).rounded(radius::SELECTED)
    }

    /// Chrome on one `edge` of the window: the window's ground, and a
    /// border toward what it frames.
    fn chrome(self, edge: Edge, t: &Theme) -> Self {
        let framed = self.bg(t.panel).border_color(t.border);
        match edge {
            Edge::Top => framed.border_b_1(),
            Edge::Bottom => framed.border_t_1(),
            Edge::Left => framed.border_r_1(),
            Edge::Right => framed.border_l_1(),
        }
    }

    /// A key in its own colors, for looks with their own palette, such
    /// as onboarding's: filled with `top`.
    fn bevel(self, top: Hsla, _bottom: Hsla, _t: &Theme) -> Self {
        self.bg(top)
    }

    /// A field with its own `floor`.
    fn sunk(self, floor: Hsla, t: &Theme) -> Self {
        self.well(t).bg(floor)
    }

    /// Floating over the rest, keeping its fill: the soft shadow under
    /// a menu.
    fn lifted(self, t: &Theme) -> Self {
        self.shadow(shadow::menu(t))
    }
}

impl<E: Styled> Material for E {}

// Rules.

/// A thin line: between rows, and a thematic break in a reply.
pub fn rule(t: &Theme) -> Div {
    div().w_full().h(size::LINE).flex_shrink_0().bg(t.hairline)
}

/// A section's head (`.h2`): its title, and `meta` in small quiet print
/// at the right when there is one.
pub fn section_header(
    title: impl Into<SharedString>,
    meta: Option<SharedString>,
    t: &Theme,
) -> Div {
    let title = title.into();
    let heading = title.to_string();
    crate::probe::attach(
        div()
            .w_full()
            .min_w(size::NONE)
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap_x(sp(3.))
            .gap_y(sp(1.5))
            .pb(sp(1.5))
            .overflow_hidden()
            .child(
                div()
                    .min_w(size::NONE)
                    .max_w_full()
                    .overflow_hidden()
                    .typeset(Type::SECTION)
                    .text_color(t.text)
                    .child(title),
            )
            .child(div().flex_1())
            // A long one wraps inside the head's width.
            .children(meta.map(|meta| {
                text(meta, Type::CAPTION, t.dim)
                    .min_w(size::NONE)
                    .max_w_full()
            })),
        heading.clone(),
        "heading",
        heading,
    )
}

// Text.

pub fn icon(icon: Icon, size: IconSize, color: Hsla) -> Svg {
    svg()
        .path(icon.path())
        .size(rems((size.0) / 16.))
        .flex_shrink_0()
        .text_color(color)
}

/// A third-party brand mark at `size` px, tinted with `color`.
pub fn brand_icon(brand: Brand, size: f32, color: Hsla) -> Svg {
    svg()
        .path(brand.path())
        .size(rems(size / 16.))
        .flex_shrink_0()
        .text_color(color)
}

/// Text in the mono face at `style`'s size.
pub fn mono(text: impl Into<SharedString>, style: Type, color: Hsla) -> Div {
    div()
        .typeset(style.mono())
        .text_color(color)
        .child(text.into())
}

/// Text at `style`, in `color`.
pub fn text(text: impl Into<SharedString>, style: Type, color: Hsla) -> Div {
    div().typeset(style).text_color(color).child(text.into())
}

/// A small quiet label over a group inside a section (`.sec`).
pub fn heading(text: &str, t: &Theme) -> Div {
    div()
        .typeset(Type::LABEL)
        .text_color(t.dim)
        .child(text.to_owned())
}

/// A screen's big title (`.title`), at `style`'s size.
pub fn title(text: impl Into<SharedString>, style: Type) -> Div {
    div()
        .typeset(style)
        .font_weight(weight::STRONG)
        .leading(1.25)
        .child(text.into())
}

/// A field's label above it.
pub fn label(text: &'static str, t: &Theme) -> Div {
    div().typeset(Type::SMALL).text_color(t.dim).child(text)
}

// Actions.

/// A plain word that can be pressed, in `ink`, with an optional leading
/// icon. It is underlined while the pointer is on it.
fn worded(
    label: SharedString,
    glyph: Option<(Icon, IconSize)>,
    ink: Hsla,
    t: &Theme,
) -> Div {
    let text = label.to_string();
    crate::probe::attach(
        div()
            .flex()
            .items_center()
            .gap(sp(1.5))
            .flex_shrink_0()
            .max_w_full()
            .font_weight(weight::EMPHASIS)
            .text_color(ink)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|style| style.underline().text_color(t.text))
            .children(glyph.map(|(glyph, size)| icon(glyph, size, ink)))
            // Cut with an ellipsis where it has no more room.
            .child(div().min_w(size::NONE).truncate().child(label)),
        text.clone(),
        "link",
        text,
    )
}

/// An action that is not the screen's main one: a plain word in medium
/// weight, at the size of the text around it, underlined under the
/// pointer.
pub fn link_action(label: impl Into<SharedString>, t: &Theme) -> Div {
    worded(label.into(), None, t.text, t)
}

/// [`link_action`] at `style`.
pub fn text_link(text: impl Into<SharedString>, style: Type, t: &Theme) -> Div {
    link_action(text, t).typeset(style)
}

/// A link that navigates somewhere: a quiet word in small print,
/// underlined under the pointer.
pub fn link(label: impl Into<SharedString>, t: &Theme) -> Div {
    worded(label.into(), None, t.text_soft, t).typeset(Type::CAPTION)
}

/// One of a row of labelled choices (`.seg button`): the `picked` one
/// on the raised fill. Put a row of them in a [`seg_control`].
pub fn segment(label: impl Into<SharedString>, picked: bool, t: &Theme) -> Div {
    let label = label.into();
    let text = label.to_string();
    let segment = crate::probe::attach(
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(size::SEGMENT)
            .min_w(size::SEGMENT_MIN)
            .px(sp(3.))
            .typeset(Type::CONTROL)
            .whitespace_nowrap()
            .cursor_pointer()
            .child(label),
        text.clone(),
        "segment",
        text,
    );
    if picked {
        segment.bg(t.raised).text_color(t.text)
    } else {
        segment
            .text_color(t.text_soft)
            .hover(|style| style.bg(t.card))
    }
}

/// What a button does, and so how loud it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one thing to do on a screen: filled violet.
    Primary,
    /// Anything else: outlined, on the card's fill.
    Secondary,
    /// Stopping or throwing away: outlined, its label in pink.
    Danger,
}

fn kind_btn(
    label: SharedString,
    glyph: Option<AnyElement>,
    kind: ButtonKind,
    size: BtnSize,
    t: &Theme,
) -> Div {
    match kind {
        ButtonKind::Primary => {
            btn_with(glyph, label, None, BtnKind::Primary, size, t)
        }
        ButtonKind::Secondary => {
            btn_with(glyph, label, None, BtnKind::Plain, size, t)
        }
        ButtonKind::Danger => {
            btn_with(glyph, label, None, BtnKind::Plain, size, t)
                .text_color(t.red)
        }
    }
}

/// A small button for headers, lists and toolbars (`.btn`).
pub fn button(
    label: impl Into<SharedString>,
    kind: ButtonKind,
    t: &Theme,
) -> Div {
    kind_btn(label.into(), None, kind, BtnSize::Base, t)
}

// Marks.

/// The icon a state is shown with, in its color: see [`status_icon`].
pub fn mark(state: State, t: &Theme) -> Svg {
    status_icon(state, t)
}

/// The height of a step's line in a stretch of calls (ADR 0060): its
/// square sits in the middle, where the spine meets it.
pub const STEP_ROW: Rems = size::FEED_ROW;

/// A name in mono over a violet line (`.word`), as a word the person
/// can change, with an optional leading icon: a branch, a repository, a
/// model.
pub fn chip(
    glyph: Option<Icon>,
    text: impl Into<SharedString>,
    style: Type,
    color: Hsla,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(sp(1.5))
        .flex_shrink_0()
        .pb(size::LINE)
        .border_b_1()
        .border_color(t.accent_text)
        .children(glyph.map(|glyph| icon(glyph, IconSize::COMPACT, color)))
        .child(mono(text, style, color))
}

/// A short value in mono in an outline (`.tool`): a field name, a path,
/// a permission level.
pub fn tag(
    text: impl Into<SharedString>,
    style: Type,
    color: Hsla,
    t: &Theme,
) -> Div {
    mono(text, style, color)
        .flex_shrink_0()
        .px(sp(1.75))
        .py(sp(0.5))
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::TAG)
}

// Bars.

/// A share as 20 bars `height` px tall: `share` of them in `fill`, the
/// rest in `track`. Any share above none lights a bar.
pub fn bar(share: f32, height: f32, fill: Hsla, track: Hsla) -> Div {
    let share = share.clamp(0.0, 1.0);
    let lit = (share * BARS as f32).round() as usize;
    let lit = if share > 0. { lit.max(1) } else { 0 };
    div()
        .flex()
        .w_full()
        .min_w(size::NONE)
        .h(rems(height / 16.))
        .gap(sp(0.75))
        .children((0..BARS).map(|n| {
            div()
                .flex_1()
                .min_w(size::NONE)
                .h_full()
                .rounded(radius::BAR)
                .bg(if n < lit { fill } else { track })
        }))
}

// Blocks.

/// A block in a column of them (`.card`): the card's fill in a thin
/// border, clipping what it holds.
pub fn card(t: &Theme) -> Div {
    feed_card(false, Hang::Flush, t)
}

/// A block on a task screen: the card's fill in a thin border, with
/// `steps` of room around what it holds.
pub fn panel(steps: f32, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .p(sp(steps))
        .bg(t.card)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::LARGE)
}

/// The darker well a result sits in (`.json`): what it holds one under
/// the other, padded.
pub fn band(t: &Theme) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(sp(2.))
        .px(sp(3.5))
        .py(sp(3.))
        .bg(t.well)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::BOX)
}

/// A small labelled number.
pub fn stat(label: &str, value: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(sp(1.))
        .child(text(label.to_owned(), Type::LABEL, t.dim))
        .child(mono(value, Type::LEAD, t.text))
}

/// A line of news in a rounded box: waiting, or a failure. One in the
/// refusal's color sits on its wash.
pub fn notice(
    glyph: Icon,
    text: impl Into<SharedString>,
    tone: Hsla,
    style: Type,
    t: &Theme,
) -> Div {
    let bad = tone == t.red;
    div()
        .flex()
        .items_center()
        .gap(sp(2.5))
        .px(sp(3.5))
        .py(sp(2.5))
        .border_1()
        .border_color(if bad { t.red_border } else { t.border_strong })
        .bg(if bad { t.red_soft } else { t.card })
        .rounded(radius::BOX)
        .typeset(style)
        .text_color(if bad { t.red } else { t.text_soft })
        .child(icon(glyph, IconSize::LARGE, tone))
        .child(div().flex_1().min_w(size::NONE).child(text.into()))
}

/// A modal dialog over a dimmed backdrop: a title, a message and what
/// to do about it. Callers put their buttons in `actions` and handle
/// dismissal.
pub fn dialog(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    actions: impl IntoElement,
    t: &Theme,
) -> Div {
    modal(
        icon(Icon::Warning, IconSize::LARGE, t.red),
        title,
        message,
        None,
        actions,
        t,
    )
}

/// A modal over a dimmed backdrop: a title, a message, then anything
/// the message asks for (a field, a choice) above the actions.
pub fn modal(
    glyph: Svg,
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    body: Option<AnyElement>,
    actions: impl IntoElement,
    t: &Theme,
) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(sp(4.))
        .bg(t.scrim)
        // What is under it neither scrolls nor takes clicks.
        .occlude()
        .child(
            // A set width, not a share of the backdrop, so wrapped text
            // is measured at the width it is drawn at.
            div()
                .w(size::DIALOG)
                .max_w_full()
                .flex()
                .flex_col()
                .gap(sp(3.))
                .p(sp(5.))
                .raised(t)
                .lifted(t)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(2.5))
                        .child(glyph)
                        .child(
                            // Shrinks to the box, so a long title wraps
                            // instead of running out of it.
                            div()
                                .flex_1()
                                .min_w(size::NONE)
                                .typeset(Type::SECTION)
                                .text_color(t.text)
                                .child(title.into()),
                        ),
                )
                .child(
                    div()
                        .typeset(Type::SMALL)
                        .leading(1.55)
                        .text_color(t.text_soft)
                        .child(message.into()),
                )
                .children(body)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(sp(2.))
                        .child(actions),
                ),
        )
}

/// An empty state.
pub fn empty(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .justify_center()
        .py(sp(12.))
        .text_color(t.dim)
        .child(text.into())
}

// Forms.

/// A text field (`.search`): the card's fill in a thin border, 44 px so
/// a finger hits it.
pub fn field(input: &Entity<TextInput>, mono: bool, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .h(control::LARGE)
        .px(sp(3.))
        .well(t)
        .typeset(if mono { Type::SMALL.mono() } else { Type::BODY })
        .text_color(t.text)
        .child(input.clone())
}

/// An on/off switch: a rounded track with a square thumb, at the left
/// on the raised fill when off, at the right on violet when on. Callers
/// add the id and the click.
pub fn switch(on: bool, t: &Theme) -> Div {
    div()
        .w(size::SWITCH_W)
        .h(size::SWITCH_H)
        .flex_shrink_0()
        .flex()
        .items_center()
        .px(sp(0.5))
        .border_1()
        .rounded(radius::CONTROL)
        .when(on, |track| {
            track
                .accent_key(t)
                .border_color(t.roles.primary)
                .justify_end()
        })
        .when(!on, |track| {
            track.bg(t.raised).border_color(t.border_strong)
        })
        .cursor_pointer()
        .child(
            div()
                .size(size::SWITCH_THUMB)
                .rounded(radius::KEY)
                .bg(if on { t.roles.on_primary } else { t.dim }),
        )
}

/// A rounded checkbox: 18 px, or 20 px for a phone's touch rows.
pub fn checkbox(checked: bool, large: bool, t: &Theme) -> Div {
    let checkbox = div()
        .size(if large {
            size::CHECKBOX_TOUCH
        } else {
            size::CHECKBOX
        })
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::SMALL);
    if checked {
        checkbox.accent_key(t).child(icon(
            Icon::Check,
            if large {
                IconSize::BASE
            } else {
                IconSize::SMALL
            },
            t.roles.on_primary,
        ))
    } else {
        checkbox.bg(t.card).border_1().border_color(t.border_strong)
    }
}

// Layout.

/// A scrolling screen body with a page's padding (`.pgc`).
pub fn screen(
    id: &'static str,
    compact: bool,
    content: impl IntoElement,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(4.5))
                .px(sp(if compact { 4. } else { 6. }))
                .pt(sp(if compact { 4. } else { 5. }))
                .pb(sp(if compact { 4. } else { 8. }))
                .child(content),
        )
}

/// A scrolling phone body.
pub fn phone_body(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(sp(4.))
        .px(sp(4.))
        .py(sp(4.))
        .typeset(Type::BODY)
}

/// Anything, as an element.
pub fn any(element: impl IntoElement) -> AnyElement {
    element.into_any_element()
}

/// A table (`.tbl`): a header row in small quiet print over a line
/// (left out with its line when `head` is empty), rows split by lines,
/// each cell lined up as its column says. Columns share the width; long
/// cells wrap. A row may have fewer or more cells than the head.
pub fn table(
    align: &[crate::markdown::Align],
    head: Vec<AnyElement>,
    rows: Vec<Vec<AnyElement>>,
    t: &Theme,
) -> Div {
    weighted_table(align, &[], head, rows, t)
}

/// [`table`], each column taking its share of the width by `weights`;
/// a column without one takes a share of 1.
pub fn weighted_table(
    align: &[crate::markdown::Align],
    weights: &[f32],
    head: Vec<AnyElement>,
    rows: Vec<Vec<AnyElement>>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .when(!head.is_empty(), |table| {
            table.child(table_head(head, align, weights, t))
        })
        .children(
            rows.into_iter()
                .map(|cells| table_row(cells, align, weights, t)),
        )
}

/// A fenced block of code from a reply, in the monospace face in a
/// well, with its language on a line of its own over it, at the right.
pub fn code_block(lang: Option<&str>, text: &str, t: &Theme) -> Div {
    well_code(lang, text, None, true, t)
}

/// Code in a well, as a tool's body shows it (ADR 0060): with each
/// line's number in a gutter from `first` when given, and no label: the
/// call's line says what it is. Numbered lines do not wrap, so each
/// number stays beside its line.
pub fn numbered_code_block(
    lang: Option<&str>,
    text: &str,
    first: Option<u32>,
    t: &Theme,
) -> Div {
    well_code(lang, text, first, false, t)
}

/// Code in a well (`.json`), in `lang`'s colors, its language over it
/// when `labeled`.
fn well_code(
    lang: Option<&str>,
    text: &str,
    first: Option<u32>,
    labeled: bool,
    t: &Theme,
) -> Div {
    let code = Type::CODE.leading(1.6);
    let gutter = first.map(|first| {
        let count = text.lines().count().max(1) as u32;
        let numbers: Vec<String> =
            (first..first + count).map(|n| n.to_string()).collect();
        div()
            .flex_shrink_0()
            .pr(sp(3.5))
            .text_right()
            .typeset(code)
            .text_color(t.dim)
            .child(numbers.join("\n"))
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .px(sp(3.5))
        .py(sp(3.))
        .bg(t.well)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::BOX)
        .overflow_hidden()
        // Its language, on a line of its own at the right, over the
        // code and never on it.
        .children(lang.filter(|_| labeled).map(|lang| {
            div().flex().justify_end().pb(sp(1.)).child(mono(
                lang.to_owned(),
                Type::MICRO,
                t.dim,
            ))
        }))
        .child(
            div().flex().children(gutter).child(
                div()
                    .flex_1()
                    .min_w(size::NONE)
                    .when(first.is_some(), |code| {
                        code.whitespace_nowrap().overflow_x_hidden()
                    })
                    .child(
                        match lang
                            .and_then(crate::syntax::Lang::of_name)
                            .filter(|_| !text.is_empty())
                        {
                            Some(lang) => {
                                let parts =
                                    crate::syntax::highlight_cached(lang, text);
                                div()
                                    .typeset(code)
                                    .text_color(t.text_soft)
                                    .child(crate::select::selectable(
                                        gpui::StyledText::new(text.to_owned())
                                            .with_runs(crate::syntax::runs(
                                                text,
                                                &parts,
                                                t.text_soft,
                                                &t.syntax,
                                            )),
                                    ))
                            }
                            None => div()
                                .typeset(code)
                                .text_color(t.text_soft)
                                .child(crate::select::selectable(
                                    gpui::StyledText::new(text.to_owned()),
                                )),
                        },
                    ),
            ),
        )
}

/// One line of code in the mono face, the byte ranges in `marked` on a
/// cyan wash (`.hit mark`): a line a search found, and where. It does
/// not wrap.
pub fn marked_line(
    text: &str,
    marked: &[std::ops::Range<usize>],
    t: &Theme,
) -> Div {
    div()
        .typeset(Type::CODE)
        .text_color(t.text)
        .whitespace_nowrap()
        .overflow_hidden()
        .child(crate::select::selectable(washed(
            text,
            marked,
            t.text,
            t.match_wash,
        )))
}

/// Quoted blocks, set off by a bar on the left.
pub fn quote(children: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(sp(2.))
        .pl(sp(3.5))
        .border_l_2()
        .border_color(t.border_strong)
        .text_color(t.text_soft)
        .children(children)
}

/// A list item: its bullet or number, then its blocks.
pub fn list_item(marker: String, children: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .gap(sp(2.))
        .child(
            div()
                .flex_shrink_0()
                .min_w(sp(4.))
                .text_color(t.dim)
                .child(marker),
        )
        .child(
            div()
                .flex_1()
                .min_w(size::NONE)
                .flex()
                .flex_col()
                .gap(sp(1.5))
                .children(children),
        )
}

/// A heading in a reply: 1 is largest; from 3 on, body size in
/// semibold.
pub fn md_heading(level: u8, content: AnyElement, t: &Theme) -> Div {
    div()
        .pt(sp(1.))
        .text_color(t.text)
        .typeset(match level {
            1 => Type::HEADING,
            2 => Type::SUBTITLE,
            _ => Type::BODY,
        })
        .font_weight(weight::STRONG)
        .child(content)
}

/// `text` as a QR code, `size` px square: black modules on a white
/// plate with a quiet zone, whatever the theme, so any camera reads it.
/// `None` if the text does not fit a QR code.
pub fn qr_code(text: &str, size: f32) -> Option<Div> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let dark: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    // Four modules of quiet zone on each side, as the standard asks.
    let module = size / (width + 8) as f32;
    let modules = gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let black = gpui::rgb(0x000000);
            // A module's side as drawn, at whatever the zoom is.
            let module = bounds.size.width / width as f32;
            for (n, _) in dark.iter().enumerate().filter(|(_, dark)| **dark) {
                let (x, y) = ((n % width) as f32, (n / width) as f32);
                let origin = gpui::point(
                    bounds.left() + module * x,
                    bounds.top() + module * y,
                );
                // A hair wider, so neighbours meet without seams.
                let side =
                    gpui::size(module + gpui::px(0.3), module + gpui::px(0.3));
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(origin, side),
                    black,
                ));
            }
        },
    )
    .size(rems((module * width as f32) / 16.));
    Some(
        div()
            .size(rems((size) / 16.))
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgb(0xffffff))
            .child(modules),
    )
}

/// [`qr_code`] as a screen shows it: its white plate with rounded
/// corners, in a thin border.
pub fn printed_qr_code(text: &str, size: f32, t: &Theme) -> Option<Div> {
    Some(
        qr_code(text, size)?
            .flex_shrink_0()
            .rounded(radius::BOX)
            .border_1()
            .border_color(t.border_strong)
            .overflow_hidden(),
    )
}

/// What a plugin's note in a transcript says in its header.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteHead {
    /// The plugin's name, beside its icon.
    pub plugin: String,
    /// Optional plugin-declared semantic accent (ADR 0068).
    pub accent: Option<heiko_ui_data::theme::Accent>,
    pub icon: Icon,
    pub tone: Tone,
    /// What it says, in marked-up prose.
    pub text: String,
    /// Cost, latency or confidence, in small print.
    pub detail: Option<String>,
}

/// What a click on a note's header does.
pub type OnClick =
    Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static>;

/// A plugin's note in a transcript: its header, and a body under it.
///
/// - `folds`: when the body folds, whether it is open; a click on the
///   header (`on_toggle`) opens or closes it. On a phone nothing folds.
/// - `link`: what sits at the header's end, such as "Details".
#[allow(clippy::too_many_arguments)]
pub fn note(
    id: impl Into<gpui::ElementId>,
    head: NoteHead,
    folds: Option<bool>,
    on_toggle: Option<OnClick>,
    link: Option<AnyElement>,
    body: Option<AnyElement>,
    compact: bool,
    t: &Theme,
) -> Div {
    let folds = folds.filter(|_| !compact);
    let open = folds.unwrap_or(true);
    // A plugin speaks in its own color; a note that warns, in its tone.
    let warns = matches!(head.tone, Tone::Danger | Tone::Warn);
    let ink = match head.tone {
        Tone::Info | Tone::Quiet => t
            .roles
            .plugin_with(&head.plugin, head.accent)
            .unwrap_or(t.tone(head.tone)),
        tone => t.tone(tone),
    };
    let header = div()
        .id(id)
        .flex()
        .items_center()
        .gap(sp(2.))
        .when(folds.is_some(), |row| {
            row.cursor_pointer()
                .child(icon(
                    if open { Icon::Down } else { Icon::Chevron },
                    IconSize::SMALL,
                    t.dim,
                ))
                .when_some(on_toggle, |row, toggle| row.on_click(toggle))
        })
        .child(icon(head.icon, IconSize::COMPACT, ink))
        .child(
            div()
                .flex_shrink_0()
                .text_color(ink)
                .child(head.plugin.clone()),
        )
        .when(!compact && !head.text.is_empty(), |row| {
            row.child(div().min_w(size::NONE).child(crate::prose::rich(
                &head.text,
                t.text_soft,
                t,
            )))
        })
        .child(div().flex_1())
        .when_some(head.detail.clone().filter(|_| !compact), |row, detail| {
            row.child(mono(detail, Type::MICRO, t.dim).flex_shrink_0())
        })
        .children(link);
    let indent = match (compact, folds.is_some()) {
        (true, _) => 0.,
        (false, true) => 9.,
        (false, false) => 5.,
    };
    // A note is a line of the transcript, quieter than what the agent
    // says; one that warns sits in a box on its tone's wash.
    let (edge, wash) = match head.tone {
        Tone::Danger => (t.red_border, t.red_soft),
        _ => (t.accent_border, t.blue_soft),
    };
    div()
        .flex()
        .flex_col()
        .gap(sp(2.))
        .typeset(Type::CAPTION)
        .when(warns, |card| {
            card.px(sp(3.5))
                .py(sp(2.5))
                .border_1()
                .border_color(edge)
                .bg(wash)
                .rounded(radius::BOX)
        })
        .child(header)
        .when(compact && !head.text.is_empty(), |card| {
            card.child(
                div()
                    .text_color(t.text_soft)
                    .line_height(relative(1.45))
                    .child(crate::prose::rich(&head.text, t.text_soft, t)),
            )
        })
        .when_some(body.filter(|_| open), |card, body| {
            card.child(div().pl(sp(indent)).child(body))
        })
}

/// A key, as a popover's hints show it (`kbd`).
pub fn key_hint(label: &'static str, t: &Theme) -> Div {
    kbd(label, t)
}

/// The keys a popover takes, in a row at its foot.
pub fn hints(keys: &[(&'static str, &'static str)], t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(sp(3.5))
        .px(sp(2.5))
        .pt(sp(2.))
        .pb(sp(1.))
        .mt(sp(1.))
        .border_t_1()
        .border_color(t.border_strong)
        .children(keys.iter().map(|(label, does)| {
            div()
                .flex()
                .items_center()
                .gap(sp(1.5))
                .child(key_hint(label, t))
                .child(text(*does, Type::CAPTION, t.dim))
        }))
}
