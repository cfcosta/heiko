use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    binding::Handle,
    plan::{
        Alignment,
        ButtonVariant,
        GraphTone,
        Justify,
        Node,
        NodeKey,
        Spacing,
        SplitSide,
        Style,
        Surface,
        VirtualList,
    },
};
use heiko_ui_data::theme::{Palette, radius, size};
use rune::{El, col, el, row, spacer};

use super::{
    Chrome,
    Draw,
    InputView,
    ShortcutHint,
    is_spacer,
    is_structural_pane,
};
use crate::style::{sp, to_rune_color};

impl<S: 'static, T: Eq> Draw<'_, S, T> {
    pub(super) fn render_header(
        &self,
        bar: &Node,
        content: &Node,
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let bar_inner =
            self.node(bar, Chrome::Header, controls, input, shortcuts)?;
        let bar = col()
            .w_full()
            .min_h(if self.compact {
                size::PHONE_TOP
            } else {
                size::TOP_BAR
            })
            .justify_center()
            .shrink_by(0.);
        let bar = if chrome == Chrome::Rail {
            bar.px(sp(2.0))
        } else {
            bar.border_sides(
                [0.0, 0.0, size::LINE, 0.0],
                to_rune_color(palette.hairline),
            )
            .px(sp(if self.compact { 3.0 } else { 4.0 }))
            .py(sp(1.5))
        }
        .child(bar_inner);
        let body =
            self.pane_body(content, chrome, controls, input, shortcuts)?;
        Ok(fill_pane(col()).children([bar, body]))
    }

    pub(super) fn render_footer(
        &self,
        bar: &Node,
        content: &Node,
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let in_rail = chrome == Chrome::Rail;
        let bar_chrome = if in_rail {
            Chrome::Rail
        } else {
            Chrome::Footer
        };
        let bar_inner =
            self.node(bar, bar_chrome, controls, input, shortcuts)?;
        let bar = if in_rail {
            col()
                .w_full()
                .shrink_by(0.)
                .px(sp(2.0))
                .py(sp(2.0))
                .child(bar_inner)
        } else {
            col()
                .w_full()
                .shrink_by(0.)
                .border_sides(
                    [size::LINE, 0.0, 0.0, 0.0],
                    to_rune_color(palette.hairline),
                )
                .px(sp(if self.compact { 2.0 } else { 4.0 }))
                .py(sp(if self.compact { 1.5 } else { 2.0 }))
                .child(bar_inner)
        };
        let body =
            self.pane_body(content, chrome, controls, input, shortcuts)?;
        Ok(fill_pane(col()).children([body, bar]))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_split(
        &self,
        width: u16,
        side: SplitSide,
        rail: &Node,
        content: &Node,
        chrome: Chrome,
        at_root: bool,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let width = &width;
        let side = &side;
        Ok({
            // Only the outermost desktop navigation split frames the
            // workspace inside an inset rounded panel; nested left splits
            // (such as Inbox's list/preview) stay flush inside it.
            let outer_desktop = !self.compact
                && at_root
                && chrome == Chrome::Main
                && *side == SplitSide::Left;
            let rail_structural = is_structural_pane(rail);
            // Only the window's own left side navigates. Any other narrow
            // side holds a page of its own: a list, a session or details.
            let rail_chrome = if outer_desktop {
                Chrome::Rail
            } else {
                Chrome::Main
            };
            let rail_el =
                self.node(rail, rail_chrome, controls, input, shortcuts)?;
            // The open tabs stand on the window's ground, above the panel.
            let (strip, content) = match content {
                Node::Header { header, content }
                    if outer_desktop && is_tab_strip(header) =>
                {
                    (Some(header.as_ref()), content.as_ref())
                }
                content => (None, content),
            };
            let strip = strip
                .map(|strip| {
                    self.node(strip, Chrome::Tabs, controls, input, shortcuts)
                })
                .transpose()?;
            let content_structural = is_structural_pane(content);
            let content_el =
                self.node(content, Chrome::Main, controls, input, shortcuts)?;
            let width = f32::from(*width).min(self.width * 0.45);
            let mut rail_box = col()
                .key("client-split-rail")
                .w(width)
                .h_full()
                .min_w(0.)
                .min_h(0.)
                .shrink_by(0.)
                .fill(to_rune_color(if outer_desktop {
                    palette.panel
                } else if *side == SplitSide::Right {
                    palette.aside
                } else {
                    palette.bg
                }));
            if !outer_desktop {
                let sides = if *side == SplitSide::Right {
                    [0.0, 0.0, 0.0, size::LINE]
                } else {
                    [0.0, size::LINE, 0.0, 0.0]
                };
                rail_box = rail_box
                    .border_sides(sides, to_rune_color(palette.hairline));
            }
            if !rail_structural {
                rail_box = rail_box.px(sp(3.0)).py(sp(2.5));
            }
            let mut content_box = col()
                .key("client-split-content")
                .min_w(0.)
                .min_h(0.)
                .fill(to_rune_color(palette.bg));
            if !content_structural {
                content_box = content_box
                    .px(sp(if self.compact { 4.0 } else { 6.0 }))
                    .py(sp(if self.compact { 3.5 } else { 5.0 }));
            }
            // Pad the outer slot rather than adding vertical margin on top
            // of `h_full()`, which would push the bottom footer past the
            // viewport edge.
            let content_slot = if outer_desktop {
                let top = if strip.is_some() { 0.0 } else { radius::LARGE };
                let corners = [top, top, radius::LARGE, radius::LARGE];
                let mut slot = col()
                    .w(0.)
                    .h_full()
                    .min_w(0.)
                    .min_h(0.)
                    .grow(1.)
                    .pb(sp(2.0))
                    .pr(sp(2.0));
                slot = match strip {
                    Some(strip) => slot.child(strip),
                    None => slot.pt(sp(2.0)),
                };
                slot.child(
                    content_box
                        .w_full()
                        .h(0.)
                        .grow(1.)
                        .corners(corners)
                        .clip_corners(corners)
                        .child(fill_pane(content_el)),
                )
            } else {
                content_box
                    .w(0.)
                    .h_full()
                    .grow(1.)
                    .child(fill_pane(content_el))
            };
            let mut split = fill_pane(row());
            if outer_desktop {
                split = split.fill(to_rune_color(palette.panel));
            }
            if *side == SplitSide::Right {
                split
                    .child(content_slot)
                    .child(rail_box.child(fill_pane(rail_el)))
            } else {
                split
                    .child(rail_box.child(fill_pane(rail_el)))
                    .child(content_slot)
            }
        })
    }

    pub(super) fn virtual_list(
        &self,
        key: &NodeKey,
        list: &VirtualList,
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let Some(on_range) = &self.on_virtual_range else {
            return Err("virtual list has no viewport controller".to_owned());
        };
        let on_range = Rc::clone(on_range);
        let height = f32::from(list.row_height);
        let start = list.start;
        let row_chrome = if chrome == Chrome::Rail {
            Chrome::Rail
        } else {
            Chrome::ListRow
        };
        let rows = list
            .rows
            .iter()
            .map(|row| {
                let view = self.node(
                    &row.content,
                    row_chrome,
                    controls,
                    input,
                    shortcuts,
                )?;
                let mut item = col()
                    .role("listitem")
                    .h(height)
                    .min_h(height)
                    .max_h(height)
                    .shrink_by(0.0)
                    .w_full()
                    .clip_rounded(0.0);
                if row_chrome == Chrome::ListRow {
                    item = item
                        .px(sp(4.0))
                        .py(sp(1.0))
                        .justify_center()
                        .border_sides(
                            [0.0, 0.0, size::LINE, 0.0],
                            to_rune_color(self.palette.hairline),
                        );
                } else if row_chrome == Chrome::Rail {
                    item = item.justify_center();
                }
                Ok((
                    row.id.clone(),
                    format!("item:{}", row.id.0),
                    item.child(view),
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let rows = Rc::new(rows);
        let keys = Rc::clone(&rows);
        let views = Rc::clone(&rows);
        let list_key = key.clone();
        let revision = list.revision.clone();
        let version = (
            list.revision.as_str(),
            list.row_height,
            start,
            rows.iter().map(|(id, _, _)| id).collect::<Vec<_>>(),
        );
        let count = list.count;
        let loaded_end = start + rows.len();
        let content = col()
            .key(format!("client-list-rows-{}", key.0))
            .growth(rune::GrowthSpec::default())
            .virtual_rows::<S>(
                list.count,
                height,
                move |_, index| match index
                    .checked_sub(start)
                    .and_then(|i| keys.get(i))
                {
                    Some((_, key, _)) => key.clone().into(),
                    None => format!("pending:{index}").into(),
                },
                move |_, index| match index
                    .checked_sub(start)
                    .and_then(|i| views.get(i))
                {
                    Some((_, _, view)) => view.clone(),
                    None => el().h(height),
                },
            )
            .virtual_rows_version(version)
            .virtual_overscan(0.25, 0.125)
            .virtual_row_set_pos(move |i| {
                (start..loaded_end)
                    .contains(&i)
                    .then_some((i + 1, Some(count)))
            })
            .on_visible_rows::<S>(move |_, range| {
                let anchor = range
                    .start
                    .checked_sub(start)
                    .and_then(|i| rows.get(i))
                    .map(|(id, _, _)| id);
                on_range(&list_key, range, anchor, &revision)
            });
        let scroller = col()
            .key(format!("client-list-{}", key.0))
            .role("list")
            .w_full()
            .min_h(0.0)
            .max_h(height * 100.0)
            .grow(1.0)
            .scroll(Default::default())
            .child(content);
        Ok(match self.virtual_scroll {
            Some(decorate) => decorate(key, list, scroller),
            None => scroller,
        })
    }

    pub(super) fn layout_row(
        &self,
        style: &Style,
        chrome: Chrome,
        children: &[Node],
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        // Block content consumes all available width when drawn alone.
        // In a row, reserve space for its siblings first.
        let flexible = |child: &Node| {
            matches!(
                child,
                Node::Prose { .. } | Node::Code { .. } | Node::Input { .. }
            )
        };
        let grows = |child: &Node| matches!(child, Node::Styled { style, .. } if style.grow == Some(true));
        let mut base = row().items_center();
        let split_between =
            style.justify == Some(Justify::Between) && children.len() >= 2;
        if style.surface != Some(Surface::Segmented)
            && (matches!(chrome, Chrome::Rail | Chrome::Footer)
                || children.iter().any(flexible)
                || children.iter().any(grows)
                || split_between
                || style.justify == Some(Justify::End))
        {
            base = base.w_full();
        }
        // Words with one thing at the far end stay beside it: a long text
        // breaks into lines of its own.
        let words_first = matches!(children, [words, gap, end]
            if is_words(words) && is_spacer(gap) && !grows(end));
        // A phone breaks a row that is too long for it. So does a narrow
        // column of a wide window when the row has only buttons, which
        // cannot shrink.
        let wraps = (self.compact || children.iter().all(is_control))
            && !words_first
            && matches!(chrome, Chrome::Main | Chrome::MainAligned)
            && !matches!(
                style.surface,
                Some(Surface::Segmented | Surface::Tab | Surface::Tabs)
            )
            && !split_between
            && !children.iter().any(flexible)
            && !children.iter().any(|node| grows(node) && !is_spacer(node));
        if wraps {
            base = base.flex_wrap();
        }
        base = match style.justify {
            Some(Justify::End) => base.justify_end(),
            Some(Justify::Spread) => base.w_full().justify_between(),
            _ => base,
        };
        let mut base = match style.align {
            None => base,
            Some(Alignment::Start) => base.items_start(),
            Some(Alignment::Center) => base.items_center(),
            Some(Alignment::End) => base.items_end(),
            Some(Alignment::Stretch) => base.items_stretch(),
        };
        let gap = match style.spacing.unwrap_or(Spacing::Normal) {
            Spacing::None => 0.0,
            Spacing::Small => 1.0,
            Spacing::Normal => 2.0,
            Spacing::Large => 4.0,
        };
        let rail_nav_index = if chrome == Chrome::Rail {
            let mut found = None;
            let mut count = 0usize;
            for (index, child) in children.iter().enumerate() {
                if is_rail_nav_button(child) {
                    found = Some(index);
                    count += 1;
                }
            }
            if count == 1 { found } else { None }
        } else {
            None
        };
        let rail_nav_selected =
            rail_nav_index.is_some_and(|i| is_selected_node(&children[i]));
        let has_trailing_detail = rail_nav_index.is_some_and(|i| {
            i + 1 < children.len() && !is_button_node(&children[i + 1])
        });
        if rail_nav_selected {
            base = base
                .fill(to_rune_color(self.palette.raised))
                .radius(radius::CONTROL);
        }
        if has_trailing_detail {
            base = base.pr(sp(2.5));
        }
        let mut rendered = Vec::with_capacity(children.len() + 1);
        for (index, node) in children.iter().enumerate() {
            let mut item =
                self.node(node, chrome, controls, input, shortcuts)?;
            let fills = split_between
                && index == 0
                && matches!(node, Node::Mount { .. });
            if rail_nav_index == Some(index) || flexible(node) || fills {
                item = item.grow(1.0).w(0.0).min_w(0.0);
            } else if words_first && index == 0 && self.compact {
                item = item.shrink().min_w(0.0);
            }
            // On a line of its own it is no wider than the phone.
            if wraps && !is_spacer(node) {
                item = item.shrink().min_w(0.0);
            }
            // The words of a button without a frame line up with what is
            // above and below the row, not with the button's padding.
            if style.surface != Some(Surface::Segmented)
                && matches!(
                    chrome,
                    Chrome::Main | Chrome::MainAligned | Chrome::Header
                )
                && is_plain_button(node)
            {
                if index == 0 {
                    item = item.ml(-sp(2.0));
                }
                if split_between && index + 1 == children.len() {
                    item = item.mr(-sp(2.0));
                }
            }
            rendered.push(item);
            if split_between && index == 0 {
                rendered.push(spacer());
            }
        }
        Ok(self.reveal(
            apply_layout_style(
                base.gap(sp(gap)).min_w(0.0).children(rendered),
                style,
                self.palette,
            ),
            style,
        ))
    }

    pub(super) fn layout_stack(
        &self,
        style: &Style,
        chrome: Chrome,
        children: &[Node],
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let mut layout = match style.align {
            None => col(),
            Some(Alignment::Start) => col().items_start(),
            Some(Alignment::Center) => col().items_center(),
            Some(Alignment::End) => col().items_end(),
            Some(Alignment::Stretch) => col().items_stretch(),
        };
        if chrome == Chrome::Rail {
            layout = layout.w_full();
        }
        let gap = match style.spacing.unwrap_or(Spacing::Normal) {
            Spacing::None => 0.0,
            Spacing::Small => 1.0,
            Spacing::Normal => 2.0,
            Spacing::Large => 4.0,
        };
        let child_chrome = if style.align.is_some() && chrome == Chrome::Main {
            Chrome::MainAligned
        } else if style.surface == Some(Surface::Card)
            && chrome == Chrome::Header
        {
            // The words of a bar keep to one line. A card in it holds
            // content, such as a note of any length.
            Chrome::Main
        } else {
            chrome
        };
        let children = children
            .iter()
            .map(|node| {
                let item =
                    self.node(node, child_chrome, controls, input, shortcuts)?;
                Ok(match own_width(node, child_chrome, self.compact) {
                    // Its words line up with the words above it.
                    Some(true) => item.self_start().ml(-sp(2.0)),
                    Some(false) => item.self_start(),
                    None => item,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(self.reveal(
            apply_layout_style(
                layout.gap(sp(gap)).min_w(0.0).children(children),
                style,
                self.palette,
            ),
            style,
        ))
    }

    /// A piece the person was led to. The key holds the value, so a new
    /// value mounts it again and scrolls to it once.
    fn reveal(&self, el: El, style: &Style) -> El {
        let Some(token) = &style.reveal else {
            return el;
        };
        let key = format!("client-reveal-{token}");
        let target = key.clone();
        let mut outer = col()
            .key(key)
            .mx(-sp(2.0))
            .my(-sp(1.0))
            .px(sp(2.0))
            .py(sp(1.0))
            .min_w(0.0)
            .self_stretch()
            .fill(to_rune_color(self.palette.raised))
            .radius(radius::CONTROL)
            .on_mount(move |_: &mut S, tx| tx.scroll_center(target.clone()));
        if style.grow == Some(true) {
            outer = outer.grow(1.0).w(0.0);
        }
        outer.child(el.w_full())
    }
}

fn apply_layout_style(mut el: El, style: &Style, palette: &Palette) -> El {
    el = match style.surface {
        Some(Surface::Card) => el
            .fill(to_rune_color(palette.card))
            .radius(radius::BOX)
            .px(sp(3.0))
            .py(sp(2.5)),
        Some(Surface::Panel) => el
            .fill(to_rune_color(palette.panel))
            .border(size::LINE, to_rune_color(palette.border))
            .radius(radius::LARGE)
            .px(sp(4.0))
            .py(sp(3.5)),
        Some(Surface::Inset) => el.px(sp(3.0)).py(sp(1.5)).border_sides(
            [0.0, 0.0, size::LINE, 0.0],
            to_rune_color(palette.hairline),
        ),
        Some(Surface::Segmented) => el
            .fill(to_rune_color(palette.well))
            .border(size::LINE, to_rune_color(palette.border))
            .radius(radius::CONTROL)
            .px(2.0)
            .py(2.0)
            .gap(2.0),
        Some(Surface::DropZone) => el
            .w_full()
            .min_h(80.0)
            .border(size::LINE, to_rune_color(palette.border))
            .radius(radius::BOX)
            .px(sp(3.0))
            .py(sp(3.0)),
        Some(Surface::Outline) => el
            .border(size::LINE, to_rune_color(palette.accent))
            .radius(radius::CONTROL)
            .px(sp(2.0))
            .py(sp(1.0)),
        Some(Surface::TableHead) => el.w_full().pb(sp(1.5)).border_sides(
            [0.0, 0.0, size::LINE, 0.0],
            to_rune_color(palette.hairline),
        ),
        Some(Surface::TableRow) => el.w_full().py(sp(1.5)).border_sides(
            [0.0, 0.0, size::LINE, 0.0],
            to_rune_color(palette.hairline),
        ),
        Some(Surface::Message) => el
            .w_full()
            .my(sp(2.0))
            .fill(to_rune_color(palette.card))
            .radius(radius::BOX)
            .px(sp(3.0))
            .py(sp(2.5)),
        Some(
            surface @ (Surface::Step
            | Surface::StepNow
            | Surface::StepBad
            | Surface::Said),
        ) => on_the_line(el, surface, palette),
        Some(Surface::Tabs) => {
            el.h(size::TAB_STRIP).w_full().items_end().shrink_by(0.0)
        }
        Some(Surface::Tab) => {
            let el = el
                .h(size::TAB_OPEN)
                .min_w(0.0)
                .shrink()
                .pl(sp(2.0))
                .pr(sp(if style.selected == Some(true) {
                    1.0
                } else {
                    2.5
                }))
                .corners([9.0, 9.0, 0.0, 0.0]);
            if style.selected == Some(true) {
                el.fill(to_rune_color(palette.bg))
            } else {
                el
            }
        }
        Some(Surface::None) | None => el,
    };
    if style.grow == Some(true) {
        el = el.grow(1.0).w(0.0).min_w(0.0);
    }
    if let Some(width) = style.width {
        el = el.w(f32::from(width)).min_w(0.0).shrink_by(0.0);
    }
    if let Some(max_w) = style.max_width {
        el = el.max_w(f32::from(max_w));
        if style.surface != Some(Surface::Tab) {
            el = el.w_full().self_center();
        }
    }
    el
}

/// A step or some words on the line that a session runs along.
fn on_the_line(el: El, surface: Surface, palette: &Palette) -> El {
    let el = el.w_full().min_w(0.0).pl(size::FEED_INDENT).child(
        rune::el()
            .pin(Some(size::FEED_LINE), Some(0.0), None, Some(0.0))
            .w(size::LINE)
            .fill(to_rune_color(palette.border_strong)),
    );
    let (state, color) = match surface {
        Surface::Step => ("done", palette.slate),
        Surface::StepNow => ("working", palette.accent_text),
        Surface::StepBad => ("failing", palette.red),
        _ => return el.py(sp(2.0)),
    };
    el.py(sp(1.0)).min_h(size::FEED_ROW).justify_center().child(
        rune::el()
            .role("mark")
            .label(state)
            .absolute(0.0, (size::FEED_ROW - size::FEED_NODE) / 2.0)
            .size(size::FEED_NODE, size::FEED_NODE)
            .radius(radius::BAR)
            .fill(to_rune_color(color)),
    )
}

/// A button, a badge or the space between them.
fn is_control(node: &Node) -> bool {
    match node {
        Node::Row { children, .. } => children.iter().all(is_control),
        node => is_spacer(node) || is_badge(node) || is_button_node(node),
    }
}

/// Text, toned or not, that does not take the free space.
fn is_words(node: &Node) -> bool {
    match node {
        Node::Text { .. } => true,
        Node::Styled { style, content } => {
            style.grow != Some(true) && is_words(content)
        }
        _ => false,
    }
}

fn is_tab_strip(node: &Node) -> bool {
    matches!(node, Node::Styled { style, .. } if style.surface == Some(Surface::Tabs))
}

/// A button that shows words alone: no frame, no fill and no width of its
/// own beyond them.
fn is_plain_button(node: &Node) -> bool {
    matches!(node, Node::Styled { style, content }
        if matches!(content.as_ref(), Node::Button { .. })
            && style.variant == Some(ButtonVariant::Ghost)
            && style.grow != Some(true)
            && style.selected != Some(true)
            && style.tone != Some(GraphTone::Info))
}

/// A button or a badge in a column is as wide as its words. Says whether
/// it is a button without a frame.
fn own_width(node: &Node, chrome: Chrome, compact: bool) -> Option<bool> {
    if is_badge(node) {
        return Some(false);
    }
    let default = Style::default();
    let outer = node;
    let (style, node) = match node {
        Node::Styled { style, content } => (style, content.as_ref()),
        node => (&default, node),
    };
    if !matches!(node, Node::Button { .. })
        || style.grow == Some(true)
        || !matches!(chrome, Chrome::Main | Chrome::ListRow)
    {
        return None;
    }
    match style.variant {
        Some(ButtonVariant::Ghost) if style.selected != Some(true) => {
            Some(is_plain_button(outer))
        }
        _ if compact => None,
        _ => Some(false),
    }
}

fn is_badge(node: &Node) -> bool {
    match node {
        Node::Styled { content, .. } => is_badge(content),
        Node::Badge { .. } => true,
        _ => false,
    }
}

fn is_button_node(node: &Node) -> bool {
    match node {
        Node::Styled { content, .. } => is_button_node(content),
        Node::Button { .. } => true,
        _ => false,
    }
}

fn is_rail_nav_button(node: &Node) -> bool {
    match node {
        Node::Styled { style, content } => {
            style.variant.is_none() && is_button_node(content)
        }
        Node::Button { .. } => true,
        _ => false,
    }
}

fn is_selected_node(node: &Node) -> bool {
    match node {
        Node::Styled { style, .. } => style.selected == Some(true),
        _ => false,
    }
}

fn fill_pane(element: El) -> El {
    element.w_full().h_full().min_w(0.).min_h(0.)
}
