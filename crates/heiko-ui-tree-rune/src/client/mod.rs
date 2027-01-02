//! Renders client plans whose live actions are supplied by the native registry.

mod controls;
mod graph;
mod layout;
mod marks;
mod track;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_compact;
#[cfg(test)]
mod tests_layout;

use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    ops::Range,
    rc::Rc,
    sync::LazyLock,
};

use heiko_ui_client::{
    binding::{ControlKey, Handle, LocalControl, MountId, Owner, Registry},
    plan::{
        BindingRef,
        MountToken,
        Node,
        NodeKey,
        Plan,
        Spacing,
        Style,
        Surface,
        VirtualList,
    },
};
use heiko_ui_data::{
    identity,
    theme::{Palette, size},
};
use rune::{El, ScrollSpec, Tx, col};

use self::{graph::graph_tone, marks::draw_badge_with_ink};
use crate::{
    prose::{draw_code_block, draw_markdown_prose},
    style::{sp, to_rune_color, tone_color},
};

static CONTROL_IDS: LazyLock<(RandomState, RandomState)> =
    LazyLock::new(|| (RandomState::new(), RandomState::new()));

pub fn control_id(control: &ControlKey) -> String {
    let (first, second) = &*CONTROL_IDS;
    format!(
        "client-{:016x}{:016x}",
        first.hash_one(control),
        second.hash_one(control)
    )
}

pub type PluginPress<S, T> = Rc<dyn Fn(&mut S, &T, &mut Tx)>;
pub type OnPress<S> = Rc<dyn Fn(&mut S, Handle, &mut Tx)>;
pub type VirtualScroll<'a> = dyn Fn(&NodeKey, &VirtualList, El) -> El + 'a;
pub type OpenState<'a> = dyn Fn(&NodeKey) -> Option<bool> + 'a;
pub type OnVirtualRange =
    Rc<dyn Fn(&NodeKey, Range<usize>, Option<&NodeKey>, &str) -> bool>;
pub(super) type InputView<'a> = dyn Fn(&NodeKey, &str) -> Option<El> + 'a;
pub(super) type ShortcutHint<'a> = dyn Fn(Handle) -> Option<String> + 'a;

pub struct Draw<'a, S, T> {
    pub palette: &'a Palette,
    pub registry: &'a Registry<T>,
    pub mount: MountId,
    pub bindings: &'a BTreeMap<BindingRef, LocalControl>,
    pub on_press: OnPress<S>,
    pub preserve_focus: Option<&'a dyn Fn(Handle) -> bool>,
    pub child: &'a dyn Fn(MountToken) -> Option<El>,
    pub is_open: Option<&'a OpenState<'a>>,
    pub on_virtual_range: Option<OnVirtualRange>,
    pub virtual_scroll: Option<&'a VirtualScroll<'a>>,
    pub compact: bool,
    pub width: f32,
}

/// One self-contained plugin tree, including all the actions it can issue.
/// The harness and the application bind exactly the same native controls.
pub struct PluginView<'a, S, T> {
    pub owner: Owner,
    pub root: Node,
    pub bindings: &'a BTreeMap<u64, T>,
    pub on_press: PluginPress<S, T>,
    pub input:
        &'a dyn Fn(&str, heiko_ui_client::plan::Editor, &str) -> Option<El>,
    pub child: &'a dyn Fn(MountToken) -> Option<El>,
    pub is_open: Option<&'a OpenState<'a>>,
    pub compact: bool,
    pub width: f32,
}

impl<S: 'static, T: Clone + Eq + 'static> PluginView<'_, S, T> {
    pub fn render(mut self) -> Result<El, String> {
        use heiko_ui_client::plan::{Control, Limits};
        if self.compact {
            collapse_rows_for_compact(&mut self.root);
        }
        let plan = Plan::new(
            self.root,
            Limits {
                depth: 64,
                nodes: 8192,
                bytes: 512 * 1024,
                children: 512,
            },
        )
        .map_err(|e| format!("invalid plugin plan: {e}"))?;
        let mut controls = Vec::new();
        let mut bindings = BTreeMap::new();
        for control in plan.controls() {
            if let Control::Enabled {
                binding,
                local,
                revision,
            } = control
            {
                let action =
                    self.bindings.get(&binding.0).ok_or_else(|| {
                        format!("missing plugin action {}", binding.0)
                    })?;
                if bindings.insert(*binding, local.clone()).is_some() {
                    return Err(format!(
                        "duplicate plugin action {}",
                        binding.0
                    ));
                }
                controls.push((
                    local.clone(),
                    action.clone(),
                    revision.as_deref(),
                ));
            }
        }
        let owner = self.owner;
        let mut registry = Registry::default();
        let mount = registry
            .mount(owner.clone())
            .map_err(|e| format!("mounting plugin: {e:?}"))?;
        registry
            .paint_at_revision(mount, controls)
            .map_err(|e| format!("binding plugin controls: {e:?}"))?;
        let registry = Rc::new(registry);
        let dispatch = registry.clone();
        let view = Draw {
            palette: &Palette::HEIKO,
            registry: &registry,
            mount,
            bindings: &bindings,
            on_press: Rc::new(move |state, handle, tx| {
                if let Some(action) = dispatch.resolve(&owner, handle) {
                    (self.on_press)(state, action, tx);
                }
            }),
            preserve_focus: None,
            child: self.child,
            is_open: self.is_open,
            on_virtual_range: None,
            virtual_scroll: None,
            compact: self.compact,
            width: self.width,
        }
        .render_with_inputs(&plan, &|key, label| {
            let (field, editor) = plan.input(key)?;
            (self.input)(field, editor, label)
        })?;
        Ok(view.view)
    }
}

/// A phone has no room for columns: their cells stand under each other,
/// without the line that names the columns. A row of anything else stays
/// one, and wraps where it is too long.
fn collapse_rows_for_compact(node: &mut Node) {
    match node {
        Node::Styled { style, content } => {
            if is_columns(content) {
                style.align = None;
                style.justify = None;
                style.spacing = Some(Spacing::Small);
                style.surface.get_or_insert(Surface::TableRow);
            }
            collapse_rows_for_compact(content);
        }
        Node::Press { content, .. } => collapse_rows_for_compact(content),
        Node::Row { .. } if is_columns(node) => {
            let Node::Row { key, children } = node else {
                return;
            };
            for child in children.iter_mut() {
                if let Node::Styled { style, .. } = child {
                    style.grow = None;
                    style.max_width = None;
                }
                collapse_rows_for_compact(child);
            }
            let key = key.take();
            let children = std::mem::take(children);
            *node = Node::Stack { key, children };
        }
        Node::Row { children, .. }
        | Node::Stack { children, .. }
        | Node::Disclosure { children, .. }
        | Node::Drawer { children, .. } => {
            children.retain(|child| {
                !matches!(child, Node::Styled { style, content }
                    if style.surface == Some(Surface::TableHead)
                        && is_columns(content))
            });
            for child in children.iter_mut() {
                collapse_rows_for_compact(child);
            }
        }
        Node::Header {
            header: a,
            content: b,
        }
        | Node::Footer {
            footer: a,
            content: b,
        }
        | Node::Split {
            rail: a,
            content: b,
            ..
        } => {
            collapse_rows_for_compact(a);
            collapse_rows_for_compact(b);
        }
        _ => {}
    }
}

/// Empty text that takes the free space of a row.
pub(super) fn is_spacer(node: &Node) -> bool {
    matches!(node, Node::Styled { style, content }
        if style.grow == Some(true)
            && style.meter.is_none()
            && matches!(content.as_ref(), Node::Text { text, .. }
                if text.is_empty()))
}

fn is_columns(node: &Node) -> bool {
    let grows = |child: &&Node| {
        !is_spacer(child)
            && matches!(child, Node::Styled { style, .. }
                if style.grow == Some(true))
    };
    matches!(node, Node::Row { children, .. }
        if children.iter().filter(grows).count() > 1)
}

pub struct Frame {
    pub view: El,
    pub controls: BTreeMap<String, Handle>,
}

/// The same look with the color of `name` as its accent.
fn with_accent(palette: &Palette, name: &str) -> Palette {
    let color = identity::color(name);
    Palette {
        accent: color,
        accent_text: color,
        blue: color,
        primary_hover: color,
        ..palette.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Chrome {
    Main,
    MainAligned,
    Rail,
    Header,
    Footer,
    ListRow,
    /// The strip of open tabs.
    Tabs,
}

pub(super) fn is_structural_pane(node: &Node) -> bool {
    match node {
        Node::Styled { content, .. } => is_structural_pane(content),
        Node::Header { .. }
        | Node::Footer { .. }
        | Node::Split { .. }
        | Node::VirtualList { .. } => true,
        _ => false,
    }
}

pub(super) fn pane_stick_bottom(node: &Node) -> bool {
    match node {
        Node::Styled { style, content } => style
            .stick_bottom
            .unwrap_or_else(|| pane_stick_bottom(content)),
        _ => false,
    }
}

impl<S: 'static, T: Eq> Draw<'_, S, T> {
    pub fn render(&self, plan: &Plan) -> Result<Frame, String> {
        self.render_with_inputs(plan, &|_, _| None)
    }

    /// A native workflow supplies authorized text controls for the frame.
    fn render_with_inputs(
        &self,
        plan: &Plan,
        input: &InputView<'_>,
    ) -> Result<Frame, String> {
        self.render_with_shortcuts(plan, input, &|_| None)
    }

    pub fn render_with_shortcuts(
        &self,
        plan: &Plan,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<Frame, String> {
        let mut controls = BTreeMap::new();
        let view = self.node_at(
            plan.root(),
            Chrome::Main,
            true,
            &mut controls,
            input,
            shortcuts,
        )?;
        Ok(Frame { view, controls })
    }

    /// Keep navigation outside a scrolling page. A split, list, or
    /// nested header or footer already owns its available height.
    pub(super) fn pane_body(
        &self,
        content: &Node,
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let body = self.node(content, chrome, controls, input, shortcuts)?;
        let pane = if is_structural_pane(content) {
            body
        } else {
            let (x, y) = match chrome {
                Chrome::Rail => (2., 2.),
                _ if self.compact => (4., 4.),
                _ => (5., 4.),
            };
            let mut scroller = col()
                .scroll(ScrollSpec {
                    stick_bottom: pane_stick_bottom(content),
                })
                .px(sp(x))
                .py(sp(y))
                .child(body.w_full().shrink_by(0.));
            if let Some(key) = content.key() {
                scroller =
                    scroller.key(format!("client-pane-scroll-{}", key.0));
            }
            scroller
        };
        Ok(pane.w_full().h(0.).min_h(0.).grow(1.))
    }

    pub(super) fn node(
        &self,
        node: &Node,
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        self.node_at(node, chrome, false, controls, input, shortcuts)
    }

    pub(super) fn node_at(
        &self,
        node: &Node,
        chrome: Chrome,
        at_root: bool,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let defaults = Style::default();
        let (node, style, _styled) = match node {
            Node::Styled { style, content } => (content.as_ref(), style, true),
            node => (node, &defaults, false),
        };
        let palette = match &style.accent {
            Some(name) => &with_accent(self.palette, name),
            None => self.palette,
        };
        let own = self.with_palette(palette);
        let this = if style.accent.is_some() { &own } else { self };
        this.styled(node, style, chrome, at_root, controls, input, shortcuts)
    }

    fn with_palette<'b>(&'b self, palette: &'b Palette) -> Draw<'b, S, T> {
        Draw {
            palette,
            registry: self.registry,
            mount: self.mount,
            bindings: self.bindings,
            on_press: Rc::clone(&self.on_press),
            preserve_focus: self.preserve_focus,
            child: self.child,
            is_open: self.is_open,
            on_virtual_range: self.on_virtual_range.clone(),
            virtual_scroll: self.virtual_scroll,
            compact: self.compact,
            width: self.width,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn styled(
        &self,
        node: &Node,
        style: &Style,
        chrome: Chrome,
        at_root: bool,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let tint = |quiet| {
            style
                .tone
                .map(|tone| tone_color(graph_tone(tone), quiet, palette))
        };
        Ok(match node {
            Node::Styled { .. } => {
                return Err("nested client styles are invalid".to_owned());
            }
            Node::Text { text: label, .. } => {
                self.render_text(label, style, chrome)
            }
            Node::Prose { markdown, .. } => {
                draw_markdown_prose(markdown, palette)
            }
            Node::Code { lang, text, .. } => {
                draw_code_block(lang.as_deref(), text, None, palette)
            }
            Node::Rule { .. } => {
                rune::rule(size::LINE, to_rune_color(palette.hairline)).w_full()
            }
            Node::Badge { text, hot, .. } => draw_badge_with_ink(
                text,
                *hot,
                palette,
                tint(to_rune_color(palette.text_soft)),
            ),
            Node::Row { children, .. } => self.layout_row(
                style, chrome, children, controls, input, shortcuts,
            )?,
            Node::Stack { key, children } => {
                let stack = self.layout_stack(
                    style, chrome, children, controls, input, shortcuts,
                )?;
                match key {
                    Some(key) if style.reveal.is_none() => {
                        stack.key(format!("client-{}", key.0))
                    }
                    _ => stack,
                }
            }
            Node::Header {
                header: bar,
                content,
            } => self.render_header(
                bar, content, chrome, controls, input, shortcuts,
            )?,
            Node::Footer {
                footer: bar,
                content,
            } => self.render_footer(
                bar, content, chrome, controls, input, shortcuts,
            )?,
            Node::Split {
                width,
                side,
                rail,
                content,
            } => self.render_split(
                *width, *side, rail, content, chrome, at_root, controls, input,
                shortcuts,
            )?,
            Node::VirtualList { key, list } => self
                .virtual_list(key, list, chrome, controls, input, shortcuts)?,
            Node::Input {
                key,
                label,
                editor: _,
                placeholder,
                submit,
                ..
            } => self.render_input(
                key,
                label,
                placeholder.as_deref(),
                *submit,
                controls,
                input,
            )?,
            Node::Mount { token, .. } => {
                (self.child)(*token).ok_or_else(|| {
                    "client plan requested an unavailable child".to_owned()
                })?
            }
            Node::Disclosure {
                key,
                title,
                open,
                toggle,
                children,
            } => self.render_disclosure(
                key, title, *open, *toggle, children, chrome, controls, input,
                shortcuts,
            )?,
            Node::Drawer {
                key,
                trigger,
                title,
                trigger_variant,
                toggle,
                children,
            } => self.render_drawer(
                key,
                trigger,
                title,
                *trigger_variant,
                *toggle,
                children,
                chrome,
                controls,
                input,
                shortcuts,
            )?,
            Node::Graph {
                key,
                height,
                nodes,
                edges,
            } => self.render_graph(
                key,
                f32::from(*height),
                nodes,
                edges,
                controls,
                shortcuts,
            )?,
            Node::Track {
                label,
                height,
                upright,
                spans,
                ..
            } => self.render_track(label, *height, *upright, spans),
            Node::Press {
                press,
                selected,
                content,
            } => {
                let content_el =
                    self.node(content, chrome, controls, input, shortcuts)?;
                self.render_press(
                    press, *selected, content, content_el, controls,
                )?
            }
            Node::Button {
                key,
                label,
                binding,
            } => self.render_button(
                key, label, *binding, style, chrome, controls, shortcuts,
            )?,
        })
    }
}
