//! Renders client plans whose live actions are supplied by the native registry.

use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    ops::Range,
    rc::Rc,
    sync::LazyLock,
};

use heiko_ui_client::{
    RecordId,
    binding::{ControlKey, Handle, LocalControl, MountId, Owner, Registry},
    plan::{
        Alignment,
        BindingRef,
        ButtonVariant,
        GraphTone,
        Justify,
        MountToken,
        Node,
        NodeKey,
        Plan,
        Spacing,
        SplitSide,
        Style,
        Surface,
        TextHierarchy,
        VirtualList,
        graph_control_key,
    },
};
use heiko_ui_data::theme::{IconSize, Palette, Type, Weight, radius, size};
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon as kit_icon},
    pieces::{self, SquareLook},
    theme::Theme,
};
use heiko_ui_plugin::tree::{MAX_CHILDREN, Tone};
use rune::{
    Cursor,
    El,
    ScrollSpec,
    Shape,
    Tx,
    canvas_with,
    col,
    el,
    row,
    spacer,
};

use crate::{
    prose::{draw_code_block, draw_markdown_prose},
    style::{
        sp,
        text_styled,
        text_styled_weighted,
        text_truncated,
        text_wrapped,
        title_type,
        to_rune_color,
        tone_color,
    },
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
type InputView<'a> = dyn Fn(&NodeKey, &str) -> Option<El> + 'a;
type ShortcutHint<'a> = dyn Fn(Handle) -> Option<String> + 'a;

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

fn collapse_rows_for_compact(node: &mut Node) {
    match node {
        Node::Styled { content, .. } => collapse_rows_for_compact(content),
        Node::Row { key, children } => {
            for child in children.iter_mut() {
                collapse_rows_for_compact(child);
            }
            let key = key.take();
            let children = std::mem::take(children);
            *node = Node::Stack { key, children };
        }
        Node::Stack { children, .. }
        | Node::Disclosure { children, .. }
        | Node::Drawer { children, .. } => {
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

pub struct Frame {
    pub view: El,
    pub controls: BTreeMap<String, Handle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chrome {
    Main,
    MainAligned,
    Rail,
    Header,
    Footer,
    ListRow,
}

fn is_structural_pane(node: &Node) -> bool {
    match node {
        Node::Styled { content, .. } => is_structural_pane(content),
        Node::Header { .. }
        | Node::Footer { .. }
        | Node::Split { .. }
        | Node::VirtualList { .. } => true,
        _ => false,
    }
}

fn pane_stick_bottom(node: &Node) -> bool {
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
    fn pane_body(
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

    fn node(
        &self,
        node: &Node,
        chrome: Chrome,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        self.node_at(node, chrome, false, controls, input, shortcuts)
    }

    fn node_at(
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
                let theme = Theme::heiko();
                let hierarchy = style.text.unwrap_or(TextHierarchy::Body);
                let mut view = match (hierarchy, chrome) {
                    (TextHierarchy::Title, _) => text_wrapped(
                        label.clone(),
                        title_type(self.compact),
                        tint(to_rune_color(palette.bright))
                            .unwrap_or_else(|| to_rune_color(palette.bright)),
                    )
                    .role("heading")
                    .level(1),
                    (TextHierarchy::Mono, _) => {
                        let quiet = to_rune_color(palette.text_soft);
                        let color = tint(quiet).unwrap_or(quiet);
                        if style.grow == Some(true) {
                            text_truncated(label.clone(), Type::CODE, color)
                        } else {
                            text_styled(label.clone(), Type::CODE, color)
                                .shrink_by(0.0)
                        }
                    }
                    (TextHierarchy::Heading, Chrome::Rail) => text_styled(
                        label.clone(),
                        Type::LABEL,
                        tint(to_rune_color(palette.muted))
                            .unwrap_or_else(|| to_rune_color(palette.muted)),
                    )
                    .pt(sp(3.0))
                    .pb(sp(1.0))
                    .px(sp(2.5))
                    .role("heading")
                    .level(2),
                    (TextHierarchy::Heading, Chrome::Header) => text_styled(
                        label.clone(),
                        Type::CONTROL,
                        tint(to_rune_color(palette.bright))
                            .unwrap_or_else(|| to_rune_color(palette.bright)),
                    )
                    .shrink_by(0.0)
                    .role("heading")
                    .level(2),
                    (TextHierarchy::Heading, _) => text_wrapped(
                        label.clone(),
                        Type::PAGE_TITLE.sized(Type::HEADING.size),
                        tint(to_rune_color(palette.bright))
                            .unwrap_or_else(|| to_rune_color(palette.bright)),
                    )
                    .role("heading")
                    .level(2),
                    (TextHierarchy::Caption, Chrome::Header) => {
                        let quiet = to_rune_color(palette.muted);
                        text_styled(
                            label.clone(),
                            Type::SMALL,
                            tint(quiet).unwrap_or(quiet),
                        )
                        .shrink_by(0.0)
                    }
                    (TextHierarchy::Caption, Chrome::Footer) => {
                        let quiet = to_rune_color(palette.muted);
                        text_styled(
                            label.clone(),
                            Type::CAPTION,
                            tint(quiet).unwrap_or(quiet),
                        )
                        .shrink_by(0.0)
                    }
                    (TextHierarchy::Caption, Chrome::Rail) => {
                        let quiet = to_rune_color(palette.muted);
                        text_wrapped(
                            label.clone(),
                            Type::CAPTION,
                            tint(quiet).unwrap_or(quiet),
                        )
                    }
                    (
                        TextHierarchy::Caption,
                        Chrome::Main | Chrome::MainAligned | Chrome::ListRow,
                    ) => {
                        let quiet = to_rune_color(palette.text_soft);
                        text_wrapped(
                            label.clone(),
                            Type::CAPTION,
                            tint(quiet).unwrap_or(quiet),
                        )
                    }
                    (TextHierarchy::Body, Chrome::Header) => {
                        let quiet = to_rune_color(palette.bright);
                        text_styled(
                            label.clone(),
                            Type::CONTROL,
                            tint(quiet).unwrap_or(quiet),
                        )
                        .shrink_by(0.0)
                    }
                    (TextHierarchy::Body, Chrome::Rail) => {
                        let quiet = to_rune_color(palette.text);
                        text_wrapped(
                            label.clone(),
                            Type::CONTROL,
                            tint(quiet).unwrap_or(quiet),
                        )
                    }
                    (TextHierarchy::Body, _) => {
                        let quiet = to_rune_color(palette.text);
                        text_wrapped(
                            label.clone(),
                            Type::BODY,
                            tint(quiet).unwrap_or(quiet),
                        )
                    }
                };
                if style.mark.is_some() || style.icon.is_some() {
                    let mut r = row().center_y().gap(sp(1.75)).min_w(0.0);
                    if let Some(mark) = style
                        .mark
                        .as_deref()
                        .and_then(|name| named_mark(name, &theme))
                    {
                        r = r.child(mark);
                    }
                    if let Some(glyph) =
                        style.icon.as_deref().and_then(named_icon)
                    {
                        r = r.child(draw_icon(
                            glyph,
                            IconSize::BASE,
                            tint(to_rune_color(palette.text_soft))
                                .unwrap_or_else(|| {
                                    to_rune_color(palette.text_soft)
                                }),
                            palette,
                            false,
                        ));
                    }
                    view = r.child(view);
                }
                if let Some(spec) = style.meter.as_deref() {
                    let bar = draw_tick_meter(
                        spec,
                        tint(to_rune_color(palette.accent))
                            .unwrap_or_else(|| to_rune_color(palette.accent)),
                        to_rune_color(palette.bar_idle),
                    );
                    view = col().w_full().gap(sp(1.25)).child(view).child(bar);
                }
                if style.grow == Some(true) {
                    view = view.grow(1.0).w(0.0).min_w(0.0);
                }
                view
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
            Node::Stack { children, .. } => self.layout_stack(
                style, chrome, children, controls, input, shortcuts,
            )?,
            Node::Header {
                header: bar,
                content,
            } => {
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
                    .shrink_by(0.)
                    .fill(to_rune_color(palette.panel))
                    .border_sides(
                        [0.0, 0.0, size::LINE, 0.0],
                        to_rune_color(palette.hairline),
                    )
                    .px(sp(if self.compact { 3.0 } else { 4.0 }))
                    .py(sp(1.5))
                    .child(bar_inner);
                let body = self
                    .pane_body(content, chrome, controls, input, shortcuts)?;
                fill_pane(col()).children([bar, body])
            }
            Node::Footer {
                footer: bar,
                content,
            } => {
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
                        .fill(to_rune_color(palette.panel))
                        .border_sides(
                            [size::LINE, 0.0, 0.0, 0.0],
                            to_rune_color(palette.hairline),
                        )
                        .px(sp(if self.compact { 2.0 } else { 4.0 }))
                        .py(sp(if self.compact { 1.5 } else { 2.0 }))
                        .child(bar_inner)
                };
                let body = self
                    .pane_body(content, chrome, controls, input, shortcuts)?;
                fill_pane(col()).children([body, bar])
            }
            Node::Split {
                width,
                side,
                rail,
                content,
            } => {
                // Only the outermost desktop navigation split frames the
                // workspace inside an inset rounded panel; nested left splits
                // (such as Inbox's list/preview) stay flush inside it.
                let outer_desktop = !self.compact
                    && at_root
                    && chrome == Chrome::Main
                    && *side == SplitSide::Left;
                let rail_structural = is_structural_pane(rail);
                let rail_el =
                    self.node(rail, Chrome::Rail, controls, input, shortcuts)?;
                let content_structural = is_structural_pane(content);
                let content_el = self.node(
                    content,
                    Chrome::Main,
                    controls,
                    input,
                    shortcuts,
                )?;
                let width = f32::from(*width).min(self.width * 0.45);
                let mut rail_box = col()
                    .key("client-split-rail")
                    .w(width)
                    .h_full()
                    .min_w(0.)
                    .min_h(0.)
                    .shrink_by(0.)
                    .fill(to_rune_color(if outer_desktop {
                        palette.bg
                    } else {
                        palette.panel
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
                let mut content_box =
                    col().key("client-split-content").min_w(0.).min_h(0.).fill(
                        to_rune_color(if outer_desktop {
                            palette.panel
                        } else {
                            palette.bg
                        }),
                    );
                if !content_structural {
                    content_box = content_box
                        .px(sp(if self.compact { 4.0 } else { 6.0 }))
                        .py(sp(if self.compact { 3.5 } else { 5.0 }));
                }
                // Pad the outer slot rather than adding vertical margin on top
                // of `h_full()`, which would push the bottom footer past the
                // viewport edge.
                let content_slot = if outer_desktop {
                    col()
                        .w(0.)
                        .h_full()
                        .min_w(0.)
                        .min_h(0.)
                        .grow(1.)
                        .py(sp(2.0))
                        .pr(sp(2.0))
                        .child(
                            content_box
                                .w_full()
                                .h(0.)
                                .grow(1.)
                                .radius(radius::LARGE)
                                .clip_rounded(radius::LARGE)
                                .border(
                                    size::LINE,
                                    to_rune_color(palette.border),
                                )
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
                    split = split.fill(to_rune_color(palette.bg));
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
            }
            Node::VirtualList { key, list } => self
                .virtual_list(key, list, chrome, controls, input, shortcuts)?,
            Node::Input {
                key,
                label,
                editor: _,
                placeholder,
                submit,
                ..
            } => {
                let mut field_el = input(key, label).ok_or_else(|| {
                    "client text field has no native binding".to_owned()
                })?;
                if let Some(placeholder) = placeholder {
                    field_el = field_el.placeholder(
                        placeholder.clone(),
                        to_rune_color(palette.dim),
                    );
                }
                if let Some(binding) = submit {
                    let (_, handle) =
                        self.control(*binding, key, None, controls)?;
                    let press = Rc::clone(&self.on_press);
                    field_el = field_el.on_submit(move |state: &mut S, tx| {
                        press(state, handle, tx);
                    });
                }
                field_el
            }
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
            } => {
                let is_open =
                    self.is_open.and_then(|f| f(key)).unwrap_or(*open);
                let label = if title.trim().is_empty() {
                    "Details".to_owned()
                } else {
                    title.clone()
                };
                let toggle_style = Style {
                    variant: Some(ButtonVariant::Ghost),
                    icon: Some(
                        if is_open { "down" } else { "chevron" }.to_owned(),
                    ),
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
                    .child(header);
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
                container
            }
            Node::Drawer {
                key,
                trigger,
                title,
                trigger_variant,
                toggle,
                children,
            } => {
                let is_open =
                    self.is_open.and_then(|f| f(key)).unwrap_or(false);
                let trigger_label = if trigger.trim().is_empty() {
                    "Open".to_owned()
                } else {
                    trigger.clone()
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
                    let handle = self
                        .registry
                        .handle(self.mount, local)
                        .ok_or_else(|| {
                            "client control belongs to an inactive mount"
                                .to_owned()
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
                        title.clone(),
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
                                rune::rule(
                                    size::LINE,
                                    to_rune_color(palette.hairline),
                                )
                                .w_full(),
                            )
                            .child(body);
                    }
                    container = container.child(sheet);
                }
                container
            }
            Node::Graph {
                key,
                height,
                nodes,
                edges,
            } => {
                let mut actions = BTreeMap::new();
                for node in nodes {
                    if let Some(binding) = node.binding {
                        let local = graph_control_key(key, &node.id);
                        let entity = RecordId::new(node.id.0.clone());
                        actions.insert(
                            node.id.0.clone(),
                            self.control(
                                binding,
                                &local,
                                Some(&entity),
                                controls,
                            )?,
                        );
                    }
                }
                draw_graph_layout(
                    f32::from(*height),
                    nodes,
                    edges,
                    self.width,
                    palette,
                    |_, node, item| {
                        let Some((id, handle)) = actions.get(&node.id.0) else {
                            return item
                                .key(format!("graph-node-{}", node.id.0));
                        };
                        let handle = *handle;
                        let press = Rc::clone(&self.on_press);
                        let hint = shortcuts(handle);
                        with_shortcut(
                            item.key(id.clone())
                                .role("button")
                                .label(node.label.clone())
                                .focusable(true)
                                .press_on_return()
                                .cursor(Cursor::Pointer)
                                .on_press_tx::<S>(move |state, tx| {
                                    press(state, handle, tx)
                                }),
                            hint,
                        )
                    },
                )
                .key(key.0.clone())
            }
            Node::Button {
                key,
                label,
                binding,
            } => {
                let disabled = style.disabled == Some(true);
                let (id, handle) = if disabled {
                    (
                        format!(
                            "client-disabled-{:?}-{}",
                            self.mount, binding.0
                        ),
                        None,
                    )
                } else {
                    let (id, handle) =
                        self.control(*binding, key, None, controls)?;
                    (id, Some(handle))
                };
                let theme = Theme::heiko();
                let selected = style.selected == Some(true);
                let variant = style.variant;
                let is_primary = !disabled
                    && (variant == Some(ButtonVariant::Primary)
                        || (variant.is_none()
                            && style.tone == Some(GraphTone::Info)));
                let is_danger = !disabled
                    && (variant == Some(ButtonVariant::Danger)
                        || (variant.is_none()
                            && style.tone == Some(GraphTone::Bad)));
                let is_chip = variant == Some(ButtonVariant::Chip);
                let is_tab = variant == Some(ButtonVariant::Tab);
                let is_secondary = variant == Some(ButtonVariant::Secondary);
                let is_ghost = variant == Some(ButtonVariant::Ghost);
                let is_segment = variant == Some(ButtonVariant::Segment);
                let is_pill = variant == Some(ButtonVariant::Pill);
                let is_check = variant == Some(ButtonVariant::Check);
                let is_switch = variant == Some(ButtonVariant::Switch);
                let quiet = to_rune_color(if disabled {
                    palette.muted
                } else if is_primary || selected {
                    palette.bright
                } else if is_danger {
                    palette.red
                } else if matches!(chrome, Chrome::Header | Chrome::Footer)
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
                let leading_mark = style
                    .mark
                    .as_deref()
                    .and_then(|name| named_mark(name, &theme));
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
                                palette.text_soft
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
                    .map(|count| pieces::badge(count, true, &theme));
                let trailing_kbd =
                    style.kbd.as_deref().map(|keys| pieces::kbd(keys, &theme));
                let label_ty =
                    if is_pill || is_segment || chrome == Chrome::ListRow {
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
                    text_styled_weighted(
                        label.clone(),
                        label_ty,
                        Weight::SEMIBOLD,
                        ink,
                    )
                    .truncate()
                } else {
                    text_styled(label.clone(), label_ty, ink).truncate()
                };
                let body = if is_chip {
                    pieces::workspace_square(
                        label.clone(),
                        if selected {
                            SquareLook::Current
                        } else {
                            SquareLook::Dim
                        },
                        &theme,
                    )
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
                            .border(
                                size::LINE,
                                to_rune_color(palette.border_strong),
                            )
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
                        row()
                            .center_y()
                            .gap(sp(2.0))
                            .min_w(0.0)
                            .child(track)
                            .child(label_text)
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
                    if chrome == Chrome::Rail {
                        content = content.w_full();
                    }
                    if let Some(mark) = leading_mark {
                        content = content.child(mark);
                    }
                    if let Some(ic) = leading_icon {
                        content = content.child(ic);
                    }
                    if !label.is_empty() {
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
                    .label(
                        style.accessible_name.as_ref().unwrap_or(label).clone(),
                    )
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
                } else if is_primary {
                    button = button
                        .px(sp(3.0))
                        .min_h(if self.compact {
                            size::BUTTON_TOUCH
                        } else {
                            size::BUTTON_MEDIUM
                        })
                        .center()
                        .shrink_by(0.0)
                        .radius(radius::CONTROL)
                        .fill(to_rune_color(palette.accent))
                        .border(size::LINE, to_rune_color(palette.accent));
                    if !self.compact && chrome == Chrome::Main {
                        button = button.self_start();
                    }
                } else if is_danger {
                    button = button
                        .px(sp(3.0))
                        .center()
                        .shrink_by(0.0)
                        .radius(radius::CONTROL)
                        .fill(to_rune_color(palette.danger_surface))
                        .border(size::LINE, to_rune_color(palette.red_border));
                    if !self.compact && chrome == Chrome::Main {
                        button = button.self_start();
                    }
                } else if is_secondary {
                    button = button
                        .px(sp(3.0))
                        .center()
                        .shrink_by(0.0)
                        .radius(radius::CONTROL)
                        .fill(to_rune_color(palette.card))
                        .border(
                            size::LINE,
                            to_rune_color(palette.border_strong),
                        );
                    if !self.compact && chrome == Chrome::Main {
                        button = button.self_start();
                    }
                } else if is_tab {
                    let b = button
                        .px(sp(2.5))
                        .min_h(if self.compact {
                            size::TAB_TOUCH
                        } else {
                            size::TAB
                        })
                        .center()
                        .shrink_by(0.0)
                        .radius(radius::CONTROL);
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
                        button = button
                            .px(sp(2.0))
                            .center()
                            .shrink_by(0.0)
                            .radius(radius::CONTROL);
                    }
                    if selected {
                        button = button.fill(to_rune_color(palette.raised));
                    }
                } else {
                    button = match chrome {
                        Chrome::Rail => {
                            let b = button
                                .min_h(if self.compact {
                                    size::BUTTON_TOUCH
                                } else {
                                    size::ROW
                                })
                                .px(sp(2.5))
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
                            let mut b = button
                                .px(sp(2.0))
                                .center()
                                .radius(radius::CONTROL);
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
                            let mut b = button
                                .px(sp(1.0))
                                .min_h(size::BUTTON_SMALL)
                                .center_y()
                                .justify_start()
                                .radius(radius::CONTROL);
                            if !self.compact {
                                b = b.self_start();
                            }
                            if selected {
                                b.fill(to_rune_color(palette.raised))
                            } else {
                                b
                            }
                        }
                        Chrome::Main | Chrome::MainAligned => {
                            let mut b = button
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
                                        palette.border
                                    }),
                                );
                            if !self.compact && chrome == Chrome::Main {
                                b = b.self_start();
                            }
                            b
                        }
                    };
                }

                if let Some(selected) = style.selected {
                    button = button.checked(selected).focus_selected(selected);
                }
                if let Some(handle) = handle {
                    if self.preserve_focus.is_some_and(|test| test(handle)) {
                        button = button
                            .keyboard_focus_only()
                            .preserve_focus_on_press(true);
                    }
                    let hover = to_rune_color(if is_primary {
                        palette.blue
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
                button
            }
        })
    }

    fn virtual_list(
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
                    item = item.px(sp(4.0)).py(sp(1.5)).border_sides(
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

    fn control(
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

    fn layout_row(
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
        if style.justify == Some(Justify::End) {
            base = base.justify_end();
        }
        let mut base = match style.align {
            None => base,
            Some(Alignment::Start) => base.items_start(),
            Some(Alignment::Center) => base.items_center(),
            Some(Alignment::End) => base.items_end(),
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
            if rail_nav_index == Some(index) || flexible(node) {
                item = item.grow(1.0).w(0.0).min_w(0.0);
            }
            rendered.push(item);
            if split_between && index == 0 {
                rendered.push(spacer());
            }
        }
        Ok(apply_layout_style(
            base.gap(sp(gap)).min_w(0.0).children(rendered),
            style,
            self.palette,
        ))
    }

    fn layout_stack(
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
        } else {
            chrome
        };
        let children = children
            .iter()
            .map(|node| {
                self.node(node, child_chrome, controls, input, shortcuts)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(apply_layout_style(
            layout.gap(sp(gap)).min_w(0.0).children(children),
            style,
            self.palette,
        ))
    }
}

fn apply_layout_style(mut el: El, style: &Style, palette: &Palette) -> El {
    el = match style.surface {
        Some(Surface::Card) => el
            .fill(to_rune_color(palette.card))
            .border(size::LINE, to_rune_color(palette.border))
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
        Some(Surface::TableHead) => {
            el.w_full().px(sp(4.0)).py(sp(2.0)).border_sides(
                [0.0, 0.0, size::LINE, 0.0],
                to_rune_color(palette.border),
            )
        }
        Some(Surface::None) | None => el,
    };
    if style.grow == Some(true) {
        el = el.grow(1.0).w(0.0).min_w(0.0);
    }
    if let Some(max_w) = style.max_width {
        el = el.max_w(f32::from(max_w)).w_full().self_center();
    }
    el
}

fn draw_tick_meter(
    spec: &str,
    filled_color: rune::Color,
    idle_color: rune::Color,
) -> El {
    let (filled, total) = spec
        .split_once('/')
        .and_then(|(a, b)| {
            Some((
                a.trim().parse::<usize>().ok()?,
                b.trim().parse::<usize>().ok()?,
            ))
        })
        .unwrap_or((0, 24));
    let total = total.clamp(1, 32);
    let filled = filled.min(total);
    let mut ticks = row().w_full().gap(2.0);
    for i in 0..total {
        ticks = ticks.child(
            el().grow(1.0)
                .w(0.0)
                .h(6.0)
                .radius(radius::BAR)
                .fill(if i < filled { filled_color } else { idle_color }),
        );
    }
    ticks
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

fn named_icon(name: &str) -> Option<Icon> {
    match name {
        "inbox" => Some(Icon::Target),
        "issues" => Some(Icon::Text),
        "ask" => Some(Icon::Question),
        _ => Icon::named(name),
    }
}

fn draw_icon(
    glyph: Icon,
    size: IconSize,
    color: rune::Color,
    palette: &Palette,
    is_primary: bool,
) -> El {
    if glyph == Icon::Spinner {
        let spinner_color = if is_primary {
            color
        } else {
            to_rune_color(palette.green)
        };
        pieces::working_spinner(size.0, spinner_color)
    } else {
        kit_icon(glyph, size, color)
    }
}

static MARK_CHECK: rune::Icon = rune::Icon {
    name: "heiko-mark-check",
    view: 14.0,
    body: r#"<path d="M3.2 7.3l2.4 2.4 5.2-5.4" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MARK_REVIEW: rune::Icon = rune::Icon {
    name: "heiko-mark-review",
    view: 14.0,
    body: r#"<path d="M7 2.8v5.2M4.6 5.9L7 8.3l2.4-2.4M3.6 10.8h6.8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MARK_ASK: rune::Icon = rune::Icon {
    name: "heiko-mark-ask",
    view: 14.0,
    body: r#"<path d="M4.9 5.0a2.2 2.2 0 1 1 3.2 2.0c-.7.35-1.1.8-1.1 1.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><circle cx="7" cy="11.0" r="1.05" fill="currentColor"/>"#,
};

static MARK_FAILED: rune::Icon = rune::Icon {
    name: "heiko-mark-failed",
    view: 14.0,
    body: r#"<path d="M4.2 4.2l5.6 5.6M9.8 4.2l-5.6 5.6" fill="none" stroke="currentColor" stroke-width="2.0" stroke-linecap="round"/>"#,
};

static MARK_HELD: rune::Icon = rune::Icon {
    name: "heiko-mark-held",
    view: 14.0,
    body: r#"<path d="M5.0 3.8v6.4M9.0 3.8v6.4" fill="none" stroke="currentColor" stroke-width="2.0" stroke-linecap="round"/>"#,
};

static MARK_FLAGGED: rune::Icon = rune::Icon {
    name: "heiko-mark-flagged",
    view: 14.0,
    body: r#"<path d="M4.2 11.2V3.0h5.6l-1.5 2.2 1.5 2.2H4.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MARK_GOAL: rune::Icon = rune::Icon {
    name: "heiko-mark-goal",
    view: 14.0,
    body: r#"<rect x="4.5" y="4.5" width="5" height="5" rx="1.2" fill="currentColor"/>"#,
};

const MARK_BADGE_SIZE: f32 = 16.0;
const MARK_BADGE_RADIUS: f32 = 4.0;
const MARK_GLYPH_SIZE: f32 = 12.0;

fn filled_status_mark(
    bg: rune::Color,
    glyph: &'static rune::Icon,
    t: &Theme,
) -> El {
    row()
        .center()
        .size(MARK_BADGE_SIZE, MARK_BADGE_SIZE)
        .radius(MARK_BADGE_RADIUS)
        .shrink_by(0.0)
        .fill(bg)
        .child(rune::icon(glyph, MARK_GLYPH_SIZE).color(t.panel))
}

fn named_mark(name: &str, t: &Theme) -> Option<El> {
    if let Some(letters) = name.strip_prefix("owner-filled:") {
        return Some(pieces::workspace_square(letters, SquareLook::Filled, t));
    }
    if let Some(letters) = name.strip_prefix("owner:") {
        return Some(pieces::workspace_square(letters, SquareLook::Current, t));
    }
    let state = match name {
        "running" | "working" => State::Working,
        "ask" | "asks" | "waiting" => State::Asks,
        "failed" | "error" => State::Failing,
        "done" | "met" | "finished" => State::Met,
        "review" => State::Review,
        "stopped" | "idle" => State::Idle,
        "held" | "paused" => State::Held,
        "flagged" => State::Flagged,
        "goal" => State::Goal,
        _ => return None,
    };
    Some(match state {
        State::Working => row()
            .center()
            .size(MARK_BADGE_SIZE, MARK_BADGE_SIZE)
            .radius(MARK_BADGE_RADIUS)
            .shrink_by(0.0)
            .fill(t.green_soft)
            .border(1.5, t.green)
            .child(pieces::working_spinner(10.0, t.green)),
        State::Met => filled_status_mark(t.green, &MARK_CHECK, t),
        State::Idle => filled_status_mark(t.dim, &MARK_CHECK, t),
        State::Review => filled_status_mark(t.green, &MARK_REVIEW, t),
        State::Asks => filled_status_mark(t.accent_text, &MARK_ASK, t),
        State::Failing | State::Limit => {
            filled_status_mark(t.red, &MARK_FAILED, t)
        }
        State::Held | State::Cap => {
            filled_status_mark(t.accent_text, &MARK_HELD, t)
        }
        State::Flagged => filled_status_mark(t.text_soft, &MARK_FLAGGED, t),
        State::Goal => filled_status_mark(t.dim, &MARK_GOAL, t),
    })
}

fn graph_tone(tone: GraphTone) -> Tone {
    match tone {
        GraphTone::Neutral => Tone::Neutral,
        GraphTone::Good => Tone::Good,
        GraphTone::Warn => Tone::Warn,
        GraphTone::Bad => Tone::Bad,
        GraphTone::Info => Tone::Info,
    }
}

fn fill_pane(element: El) -> El {
    element.w_full().h_full().min_w(0.).min_h(0.)
}

fn with_shortcut(element: El, hint: Option<String>) -> El {
    match hint {
        Some(hint) => element.shortcut_hint(hint),
        None => element,
    }
}

fn draw_badge_with_ink(
    content: &str,
    hot: bool,
    palette: &Palette,
    ink: Option<rune::Color>,
) -> El {
    let (bg, fg) = if hot {
        (to_rune_color(palette.red), to_rune_color(palette.panel))
    } else {
        (
            to_rune_color(palette.raised),
            to_rune_color(palette.text_soft),
        )
    };
    el().min_w(size::BADGE_MIN)
        .h(size::BADGE)
        .px(sp(1.5))
        .center()
        .fill(bg)
        .radius(radius::SMALL)
        .child(text_truncated(
            content.to_owned(),
            Type::COUNT,
            ink.unwrap_or(fg),
        ))
}

const REM: f32 = 16.0;

fn draw_graph_layout(
    height_rems: f32,
    nodes: &[heiko_ui_client::plan::GraphNode],
    edges: &[[NodeKey; 2]],
    available_width: f32,
    palette: &Palette,
    decorate: impl Fn(usize, &heiko_ui_client::plan::GraphNode, El) -> El,
) -> El {
    let height_px = height_rems.clamp(4.0, 40.0) * REM;
    let width_px = available_width.max(40.0);

    let spot = |id: &str| {
        nodes.iter().find(|n| n.id.0 == id).map(|n| {
            let x: f32 = n.x.into();
            let y: f32 = n.y.into();
            ((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)), n.focus)
        })
    };
    let accent = to_rune_color(palette.accent_text);
    let border = to_rune_color(palette.border_strong);
    #[derive(Clone, Copy)]
    struct EdgeLine {
        from: (f32, f32),
        to: (f32, f32),
        color: rune::Color,
    }
    let mut descriptions = Vec::new();
    let lines: Vec<EdgeLine> = edges
        .iter()
        .take(MAX_CHILDREN)
        .filter_map(|[from, to]| {
            let ((a, focus_a), (b, focus_b)) = (spot(&from.0)?, spot(&to.0)?);
            descriptions.push(format!("{} → {}", from.0, to.0));
            let color = if focus_a || focus_b { accent } else { border };
            Some(EdgeLine {
                from: a,
                to: b,
                color,
            })
        })
        .collect();

    let edge_canvas = canvas_with(move |[w, h], _scale| {
        let mut shape = Shape::new();
        for edge in &lines {
            let from = [edge.from.0 * w, edge.from.1 * h];
            let to = [edge.to.0 * w, edge.to.1 * h];
            shape = shape.stroke(vec![from, to], size::LINE, edge.color);
            if let Some(arrow) = edge_arrow(from, to) {
                shape = shape.stroke(arrow.to_vec(), size::LINE, edge.color);
            }
        }
        shape
    })
    .w_full()
    .h_full()
    .key("graph-edges")
    .absolute(0.0, 0.0);
    let edge_canvas = if descriptions.is_empty() {
        edge_canvas
    } else {
        edge_canvas.role("img").label(descriptions.join(", "))
    };

    let node_w = size::GRAPH_NODE.min(width_px);
    let node_h = size::PILL;

    let drawn_nodes =
        nodes
            .iter()
            .take(MAX_CHILDREN)
            .enumerate()
            .map(|(idx, node)| {
                let ink = if node.focus {
                    accent
                } else {
                    tone_color(graph_tone(node.tone), border, palette)
                };
                let card = el()
                    .max_w(node_w)
                    .min_w(0.0)
                    .px(sp(2.0))
                    .h(node_h)
                    .center()
                    .fill(to_rune_color(palette.card))
                    .border(size::LINE, ink)
                    .radius(radius::BOX)
                    .child(text_truncated(
                        node.label.clone(),
                        Type::LABEL,
                        to_rune_color(if node.focus {
                            palette.text
                        } else {
                            palette.text_soft
                        }),
                    ));
                let x: f32 = node.x.into();
                let y: f32 = node.y.into();
                let cx = x.clamp(0.0, 1.0) * width_px;
                let cy = y.clamp(0.0, 1.0) * height_px;
                let left = (cx - node_w * 0.5)
                    .clamp(0.0, (width_px - node_w).max(0.0));
                let top = (cy - node_h * 0.5)
                    .clamp(0.0, (height_px - node_h).max(0.0));
                let item = el()
                    .w(node_w)
                    .h(node_h)
                    .center()
                    .absolute(left, top)
                    .child(card);
                decorate(idx, node, item)
            });

    el().w_full()
        .min_w(0.0)
        .h(height_px)
        .clip_soft(0.0)
        .child(edge_canvas)
        .children(drawn_nodes)
}

fn edge_arrow(from: [f32; 2], to: [f32; 2]) -> Option<[[f32; 2]; 3]> {
    let [dx, dy] = [to[0] - from[0], to[1] - from[1]];
    let length = dx.hypot(dy);
    if length < 1.0 {
        return None;
    }
    let [ux, uy] = [dx / length, dy / length];
    let tip = [
        (from[0] + to[0]) * 0.5 + ux * 4.0,
        (from[1] + to[1]) * 0.5 + uy * 4.0,
    ];
    let tail = [tip[0] - ux * 8.0, tip[1] - uy * 8.0];
    Some([
        [tail[0] - uy * 4.0, tail[1] + ux * 4.0],
        tip,
        [tail[0] + uy * 4.0, tail[1] - ux * 4.0],
    ])
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{
        ContributionId,
        PackageId,
        RecordId,
        binding::Owner,
        plan::{Limits, NodeKey},
    };
    use rune::{Cx, Env, Runtime};

    use super::*;

    #[derive(PartialEq, Eq, Clone, Debug)]
    struct Target {
        id: &'static str,
        revision: &'static str,
    }

    struct Test {
        registry: Registry<Target>,
        first: MountId,
        second: MountId,
        reversed: bool,
        received: Vec<Target>,
    }

    fn owner(surface: &str) -> Owner {
        Owner {
            window: 1,
            surface: surface.to_owned(),
            package: PackageId::new("checklist"),
            contribution: ContributionId::new("page"),
            workspace: Some(heiko_ui_plugin::OwnerId::Personal),
        }
    }

    fn control(id: &str) -> LocalControl {
        LocalControl {
            key: NodeKey("open".to_owned()),
            entity: Some(RecordId::new(id)),
        }
    }

    fn update(
        registry: &mut Registry<Target>,
        mount: MountId,
        revision: &'static str,
    ) {
        registry
            .paint(
                mount,
                [("a", "r1"), ("b", revision)].map(|(id, revision)| {
                    (control(id), Target { id, revision })
                }),
            )
            .unwrap();
    }

    fn plan(reversed: bool) -> (Plan, BTreeMap<BindingRef, LocalControl>) {
        let references = BTreeMap::from([
            (BindingRef(1), control("a")),
            (BindingRef(2), control("b")),
        ]);
        let button = |id| Node::Row {
            key: Some(NodeKey(format!("row-{id}"))),
            children: vec![Node::Button {
                key: NodeKey("open".to_owned()),
                label: "Open".to_owned(),
                binding: BindingRef(id),
            }],
        };
        let children = if reversed {
            vec![button(2), button(1)]
        } else {
            vec![button(1), button(2)]
        };
        (
            Plan::new(
                Node::Stack {
                    key: None,
                    children,
                },
                Limits::default(),
            )
            .unwrap(),
            references,
        )
    }

    fn test_draw<'a, S: 'static, T: Eq>(
        registry: &'a Registry<T>,
        mount: MountId,
        bindings: &'a BTreeMap<BindingRef, LocalControl>,
        on_press: OnPress<S>,
        width: f32,
    ) -> Draw<'a, S, T> {
        Draw {
            preserve_focus: None,
            on_virtual_range: None,
            virtual_scroll: None,
            palette: &Palette::HEIKO,
            registry,
            mount,
            bindings,
            on_press,
            child: &|_| None,
            is_open: None,
            compact: width < 720.0,
            width,
        }
    }

    fn view(state: &Test, cx: &mut Cx<Test>) -> El {
        let (plan, bindings) = plan(state.reversed);
        let render = |surface, mount| {
            test_draw(
                &state.registry,
                mount,
                &bindings,
                Rc::new(move |state: &mut Test, handle, _| {
                    if let Some(target) =
                        state.registry.resolve(&owner(surface), handle)
                    {
                        state.received.push(target.clone());
                    }
                }),
                cx.window_size().0,
            )
            .render(&plan)
            .unwrap()
            .view
        };
        col()
            .child(render("first", state.first))
            .child(render("second", state.second))
    }

    #[test]
    fn client_rune_keys_follow_the_entity_across_reorder_and_rebind() {
        for width in [390.0, 719.0, 720.0, 960.0, 1099.0, 1100.0, 1440.0] {
            let mut registry = Registry::default();
            let first = registry.mount(owner("first")).unwrap();
            let second = registry.mount(owner("second")).unwrap();
            update(&mut registry, first, "r7");
            update(&mut registry, second, "r7");
            let key = control_id(
                &registry.control_key(first, &control("b")).unwrap(),
            );
            let copy = control_id(
                &registry.control_key(second, &control("b")).unwrap(),
            );
            let previous = registry.handle(first, &control("b")).unwrap();
            assert_ne!(key, copy);
            let mut runtime = Runtime::new(
                Test {
                    registry,
                    first,
                    second,
                    reversed: false,
                    received: Vec::new(),
                },
                view,
                (width, 840.0),
                Env::new(true, 1.0),
            );
            runtime.frame(0.0);
            assert!(
                runtime
                    .elements()
                    .iter()
                    .any(|el| el.key.as_deref() == Some(key.as_str()))
            );
            runtime.state.reversed = true;
            runtime.invalidate();
            runtime.frame(0.0);
            update(&mut runtime.state.registry, first, "r8");
            runtime.invalidate();
            runtime.frame(0.0);
            runtime.try_click(&key).unwrap();
            assert_eq!(
                runtime.state.received,
                [Target {
                    id: "b",
                    revision: "r8"
                }],
                "{width}"
            );
            assert!(
                runtime
                    .state
                    .registry
                    .resolve(&owner("first"), previous)
                    .is_none()
            );
        }
    }

    #[test]
    fn client_rune_keys_reject_multiple_uses_of_a_live_control() {
        let (plan, mut bindings) = plan(false);
        bindings.insert(BindingRef(2), control("a"));
        let mut registry = Registry::default();
        let mount = registry.mount(owner("page")).unwrap();
        update(&mut registry, mount, "r7");
        let result = test_draw(
            &registry,
            mount,
            &bindings,
            Rc::new(|_: &mut (), _, _| {}),
            800.0,
        )
        .render(&plan);
        assert!(
            matches!(result, Err(error) if error.contains("repeats a native control"))
        );
    }

    struct GraphFixture {
        registry: Registry<Target>,
        mount: MountId,
        width: f32,
        plan: Plan,
        bindings: BTreeMap<BindingRef, LocalControl>,
        received: Vec<Target>,
    }

    fn graph_control(id: &str) -> LocalControl {
        LocalControl {
            key: graph_control_key(
                &NodeKey("issue-map".into()),
                &NodeKey(id.into()),
            ),
            entity: Some(RecordId::new(id)),
        }
    }

    fn graph(nodes: &[&str], edges: &[(&str, &str)]) -> Node {
        Node::Graph {
            key: NodeKey("issue-map".into()),
            height: 16.0.try_into().unwrap(),
            nodes: nodes
                .iter()
                .map(|&id| heiko_ui_client::plan::GraphNode {
                    id: NodeKey(id.into()),
                    label: "Open issue".into(),
                    x: (if id == "a" { 0.25f32 } else { 0.75f32 })
                        .try_into()
                        .unwrap(),
                    y: 0.5f32.try_into().unwrap(),
                    tone: GraphTone::Neutral,
                    focus: false,
                    binding: Some(BindingRef(if id == "a" { 1 } else { 2 })),
                })
                .collect(),
            edges: edges
                .iter()
                .map(|&(from, to)| [NodeKey(from.into()), NodeKey(to.into())])
                .collect(),
        }
    }

    fn graph_press(state: &mut GraphFixture, handle: Handle) {
        if let Some(target) = state.registry.resolve(&owner("graph"), handle) {
            state.received.push(target.clone());
        }
    }

    fn graph_view(state: &GraphFixture, _: &mut Cx<GraphFixture>) -> El {
        test_draw(
            &state.registry,
            state.mount,
            &state.bindings,
            Rc::new(|state, handle, _| graph_press(state, handle)),
            state.width,
        )
        .render(&state.plan)
        .unwrap()
        .view
    }

    fn graph_pixels(
        runtime: &mut Runtime<GraphFixture>,
    ) -> (u32, u32, Vec<u8>) {
        runtime
            .capture_subtree_pixels("graph-edges")
            .unwrap()
            .to_rgba()
            .unwrap()
    }

    #[test]
    fn client_graph_widget_paints_directed_edges_and_activates_stable_nodes() {
        for width in [390.0, 1000.0] {
            let mut registry = Registry::default();
            let mount = registry.mount(owner("graph")).unwrap();
            let a = graph_control("a");
            let b = graph_control("b");
            let target_a = Target {
                id: "a",
                revision: "r1",
            };
            let target_b = Target {
                id: "b",
                revision: "r1",
            };
            registry
                .paint(
                    mount,
                    [
                        (a.clone(), target_a.clone()),
                        (b.clone(), target_b.clone()),
                    ],
                )
                .unwrap();
            let a_key = control_id(&registry.control_key(mount, &a).unwrap());
            let b_key = control_id(&registry.control_key(mount, &b).unwrap());
            let captured = registry.handle(mount, &a).unwrap();
            let mut runtime = Runtime::new(
                GraphFixture {
                    registry,
                    mount,
                    width,
                    plan: Plan::new(
                        graph(&["a", "b"], &[("a", "b")]),
                        Limits::default(),
                    )
                    .unwrap(),
                    bindings: BTreeMap::from([
                        (BindingRef(1), a),
                        (BindingRef(2), b.clone()),
                    ]),
                    received: Vec::new(),
                },
                graph_view,
                (width, 460.0),
                Env::new(true, 1.0),
            );
            runtime.frame(0.0);
            let (w, h, forward) = graph_pixels(&mut runtime);
            assert_eq!(w, width as u32);
            assert!(h > 100);
            let middle = (h / 2) as usize;
            let row = &forward
                [(middle - 2) * w as usize * 4..(middle + 2) * w as usize * 4];
            let opaque = row
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter_map(|(index, rgba)| {
                    (rgba[3] > 10).then_some(index % w as usize)
                })
                .collect::<Vec<_>>();
            let first = *opaque.iter().min().expect("measurable rendered edge");
            let last = *opaque.iter().max().unwrap();
            assert!((first as f32 - width * 0.25).abs() < 3.0);
            assert!((last as f32 - width * 0.75).abs() < 3.0);

            runtime.try_click(&a_key).unwrap();
            assert_eq!(runtime.state.received, std::slice::from_ref(&target_a));
            runtime.state.plan =
                Plan::new(graph(&["b", "a"], &[("b", "a")]), Limits::default())
                    .unwrap();
            runtime.invalidate();
            runtime.frame(1.0 / 60.0);
            let (_, _, backward) = graph_pixels(&mut runtime);
            assert_ne!(
                forward, backward,
                "the arrow must reverse along the same line"
            );
            assert!(runtime.accessibility_action(
                &b_key,
                rune::accesskit::Action::Click,
                None
            ));
            runtime.frame(1.0 / 60.0);
            assert_eq!(
                runtime.state.received,
                [target_a.clone(), target_b.clone()]
            );
            assert_eq!(
                runtime.state.registry.resolve(&owner("graph"), captured),
                Some(&target_a)
            );

            runtime
                .state
                .registry
                .paint(mount, [(b, target_b.clone())])
                .unwrap();
            runtime.state.plan =
                Plan::new(graph(&["b"], &[]), Limits::default()).unwrap();
            runtime.invalidate();
            runtime.frame(1.0 / 60.0);
            graph_press(&mut runtime.state, captured);
            assert_eq!(runtime.state.received, [target_a, target_b]);
            assert!(runtime.find(&a_key).is_none());
        }
    }

    #[test]
    fn client_graph_widget_rejects_malformed_graphs_before_publishing() {
        use heiko_ui_client::plan::Coordinate;
        assert!(Coordinate::try_from(f32::NAN).is_err());
        assert!(Coordinate::try_from(f32::INFINITY).is_err());
        assert!(Coordinate::try_from(-0.5).is_err());
        assert!(
            Plan::new(graph(&["a", "a"], &[]), Limits::default())
                .unwrap_err()
                .message
                .contains("duplicate")
        );
        assert!(
            Plan::new(graph(&["a"], &[("a", "b")]), Limits::default())
                .unwrap_err()
                .message
                .contains("endpoint")
        );

        let mut registry = Registry::<Target>::default();
        let mount = registry.mount(owner("graph")).unwrap();
        let valid = Plan::new(graph(&["a"], &[]), Limits::default()).unwrap();
        let result = test_draw::<(), _>(
            &registry,
            mount,
            &BTreeMap::new(),
            Rc::new(|_, _, _| panic!("an invalid frame cannot act")),
            390.0,
        )
        .render(&valid);
        assert!(
            matches!(result, Err(error) if error.contains("no matching binding"))
        );
    }

    #[test]
    fn client_draw_renders_prose_code_rule_switch_and_input_options() {
        let mut registry = Registry::default();
        let mount = registry.mount(owner("primitives")).unwrap();
        let sw_on = LocalControl {
            entity: None,
            key: NodeKey("sw-on".into()),
        };
        let sw_off = LocalControl {
            entity: None,
            key: NodeKey("sw-off".into()),
        };
        let submit_ctrl = LocalControl {
            entity: None,
            key: NodeKey("token".into()),
        };
        registry
            .paint(
                mount,
                [
                    (
                        sw_on.clone(),
                        Target {
                            id: "sw-on",
                            revision: "r1",
                        },
                    ),
                    (
                        sw_off.clone(),
                        Target {
                            id: "sw-off",
                            revision: "r1",
                        },
                    ),
                    (
                        submit_ctrl.clone(),
                        Target {
                            id: "token",
                            revision: "r1",
                        },
                    ),
                ],
            )
            .unwrap();
        let bindings = BTreeMap::from([
            (BindingRef(1), sw_on),
            (BindingRef(2), sw_off),
            (BindingRef(3), submit_ctrl),
        ]);
        let plan = Plan::new(
            Node::Stack {
                key: None,
                children: vec![
                    Node::Prose {
                        key: Some(NodeKey("prose".into())),
                        markdown: "# Title\n\nBody with `code`.".into(),
                    },
                    Node::Code {
                        key: Some(NodeKey("code".into())),
                        lang: Some("rust".into()),
                        text: "fn hi() {}".into(),
                    },
                    Node::Rule {
                        key: Some(NodeKey("rule".into())),
                    },
                    Node::Styled {
                        style: Style {
                            variant: Some(ButtonVariant::Switch),
                            selected: Some(true),
                            ..Style::default()
                        },
                        content: Box::new(Node::Button {
                            key: NodeKey("sw-on".into()),
                            label: "Enabled".into(),
                            binding: BindingRef(1),
                        }),
                    },
                    Node::Styled {
                        style: Style {
                            variant: Some(ButtonVariant::Switch),
                            selected: Some(false),
                            ..Style::default()
                        },
                        content: Box::new(Node::Button {
                            key: NodeKey("sw-off".into()),
                            label: "Disabled".into(),
                            binding: BindingRef(2),
                        }),
                    },
                    Node::Input {
                        key: NodeKey("token".into()),
                        label: "Token".into(),
                        field: "token".into(),
                        editor: heiko_ui_client::plan::Editor::Secret,
                        placeholder: Some("Enter token".into()),
                        submit: Some(BindingRef(3)),
                    },
                ],
            },
            Limits::default(),
        )
        .unwrap();

        let draw = test_draw::<(), _>(
            &registry,
            mount,
            &bindings,
            Rc::new(|_, _, _| {}),
            600.0,
        );
        let edit = rune::TextEdit::new("").secure();
        let frame = draw
            .render_with_shortcuts(
                &plan,
                &|key, label| {
                    Some(
                        rune::text_input(
                            &edit,
                            rune::TextStyle::new(14.0, 400.0),
                        )
                        .key(key.0.clone())
                        .label(label),
                    )
                },
                &|_| None,
            )
            .unwrap();
        assert_eq!(frame.controls.len(), 3);
    }

    struct StaticPlanFixture {
        registry: Registry<Target>,
        mount: MountId,
        bindings: BTreeMap<BindingRef, LocalControl>,
        plan: Plan,
        width: f32,
    }

    fn static_plan_view(
        state: &StaticPlanFixture,
        _: &mut Cx<StaticPlanFixture>,
    ) -> El {
        test_draw::<StaticPlanFixture, _>(
            &state.registry,
            state.mount,
            &state.bindings,
            Rc::new(|_, _, _| {}),
            state.width,
        )
        .render(&state.plan)
        .unwrap()
        .view
    }

    fn element_size(elements: &[rune::ElementInfo], key: &str) -> (f32, f32) {
        let rect = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key:?}"))
            .rect;
        (rect[2], rect[3])
    }

    #[test]
    fn client_typography_matches_gpui_display_and_section_weights() {
        for (width, expected_title_size) in [(1200.0, 24.0), (390.0, 21.0)] {
            let mut registry = Registry::<Target>::default();
            let mount = registry.mount(owner("typography")).unwrap();
            let plan = Plan::new(
                Node::Header {
                    header: Box::new(Node::Row {
                        key: None,
                        children: vec![
                            Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Heading),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: "Issues".into(),
                                }),
                            },
                            Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Body),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: "New run".into(),
                                }),
                            },
                        ],
                    }),
                    content: Box::new(Node::Stack {
                        key: None,
                        children: vec![
                            Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Title),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: "What should this run do?".into(),
                                }),
                            },
                            Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Heading),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: "Section heading".into(),
                                }),
                            },
                        ],
                    }),
                },
                Limits::default(),
            )
            .unwrap();
            let mut runtime = Runtime::new(
                StaticPlanFixture {
                    registry,
                    mount,
                    bindings: BTreeMap::new(),
                    plan,
                    width,
                },
                static_plan_view,
                (width, 600.0),
                Env::new(true, 1.0),
            );
            heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
            runtime.frame(0.0);
            let elements = runtime.elements();
            let style_of = |label: &str| {
                elements
                    .iter()
                    .find(|el| el.text.as_deref() == Some(label))
                    .and_then(|el| el.text_style.as_ref())
                    .unwrap_or_else(|| panic!("missing text {label:?}"))
            };
            let title = style_of("What should this run do?");
            assert_eq!(title.size, expected_title_size);
            assert_eq!(title.weight, Weight::SEMIBOLD.0);
            let section = style_of("Section heading");
            assert_eq!(section.size, Type::HEADING.size);
            assert_eq!(section.weight, Weight::SEMIBOLD.0);
            let header_heading = style_of("Issues");
            assert_eq!(header_heading.size, Type::CONTROL.size);
            assert_eq!(header_heading.weight, Weight::MEDIUM.0);
            let header_body = style_of("New run");
            assert_eq!(header_body.size, Type::CONTROL.size);
            assert_eq!(header_body.weight, Weight::MEDIUM.0);
        }
    }

    #[test]
    fn client_status_marks_render_as_16px_rounded_square_badges() {
        fn mark_view(name: &&'static str, _: &mut Cx<&'static str>) -> El {
            let theme = Theme::heiko();
            row().items_start().child(
                named_mark(name, &theme)
                    .unwrap_or_else(|| panic!("missing mark {name}"))
                    .key("mark"),
            )
        }

        for name in [
            "working", "done", "review", "ask", "failed", "stopped", "held",
            "flagged", "goal",
        ] {
            let mut runtime = Runtime::new(
                name,
                mark_view,
                (64.0, 64.0),
                Env::new(true, 1.0),
            );
            runtime.frame(0.0);
            let (w, h) = element_size(&runtime.elements(), "mark");
            assert_eq!(w, MARK_BADGE_SIZE, "{name}");
            assert_eq!(h, MARK_BADGE_SIZE, "{name}");
        }
    }

    #[test]
    fn client_sidebar_selected_rows_fill_width_and_rail_footer_keeps_rail_chrome()
     {
        let mut registry = Registry::<Target>::default();
        let mount = registry.mount(owner("sidebar")).unwrap();
        let top_ctrl = LocalControl {
            key: NodeKey("open-issues".into()),
            entity: None,
        };
        let child_ctrl = LocalControl {
            key: NodeKey("open-child".into()),
            entity: None,
        };
        let footer_ctrl = LocalControl {
            key: NodeKey("open-plugins".into()),
            entity: None,
        };
        registry
            .paint(
                mount,
                [
                    (
                        top_ctrl.clone(),
                        Target {
                            id: "issues",
                            revision: "r1",
                        },
                    ),
                    (
                        child_ctrl.clone(),
                        Target {
                            id: "child",
                            revision: "r1",
                        },
                    ),
                    (
                        footer_ctrl.clone(),
                        Target {
                            id: "plugins",
                            revision: "r1",
                        },
                    ),
                ],
            )
            .unwrap();
        let top_id =
            control_id(&registry.control_key(mount, &top_ctrl).unwrap());
        let child_id =
            control_id(&registry.control_key(mount, &child_ctrl).unwrap());
        let footer_id =
            control_id(&registry.control_key(mount, &footer_ctrl).unwrap());
        let bindings = BTreeMap::from([
            (BindingRef(1), top_ctrl),
            (BindingRef(2), child_ctrl),
            (BindingRef(3), footer_ctrl),
        ]);
        let rail = Node::Footer {
            content: Box::new(Node::Stack {
                key: None,
                children: vec![
                    Node::Row {
                        key: None,
                        children: vec![
                            Node::Styled {
                                style: Style {
                                    selected: Some(true),
                                    grow: Some(true),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Button {
                                    key: NodeKey("open-issues".into()),
                                    label: "Issues".into(),
                                    binding: BindingRef(1),
                                }),
                            },
                            Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Caption),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: "3".into(),
                                }),
                            },
                        ],
                    },
                    Node::Row {
                        key: None,
                        children: vec![
                            Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Caption),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: "  ".into(),
                                }),
                            },
                            Node::Styled {
                                style: Style {
                                    selected: Some(true),
                                    mark: Some("ready".into()),
                                    grow: Some(true),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Button {
                                    key: NodeKey("open-child".into()),
                                    label: "rotation-jitter".into(),
                                    binding: BindingRef(2),
                                }),
                            },
                        ],
                    },
                ],
            }),
            footer: Box::new(Node::Styled {
                style: Style {
                    spacing: Some(Spacing::None),
                    ..Style::default()
                },
                content: Box::new(Node::Stack {
                    key: None,
                    children: vec![Node::Row {
                        key: None,
                        children: vec![Node::Styled {
                            style: Style {
                                grow: Some(true),
                                ..Style::default()
                            },
                            content: Box::new(Node::Button {
                                key: NodeKey("open-plugins".into()),
                                label: "Plugins".into(),
                                binding: BindingRef(3),
                            }),
                        }],
                    }],
                }),
            }),
        };
        let plan = Plan::new(
            Node::Split {
                width: 244,
                side: SplitSide::Left,
                rail: Box::new(rail),
                content: Box::new(Node::Text {
                    key: None,
                    text: "Main".into(),
                }),
            },
            Limits::default(),
        )
        .unwrap();
        let mut runtime = Runtime::new(
            StaticPlanFixture {
                registry,
                mount,
                bindings,
                plan,
                width: 1200.0,
            },
            static_plan_view,
            (1200.0, 800.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);
        let elements = runtime.elements();
        let (top_w, top_h) = element_size(&elements, &top_id);
        let (child_w, _) = element_size(&elements, &child_id);
        let (footer_w, footer_h) = element_size(&elements, &footer_id);
        assert!(
            top_w > 180.0,
            "selected rail nav button should fill rail width, got {top_w}"
        );
        assert!(
            child_w > 180.0,
            "indented child run button should fill remaining rail width, got {child_w}"
        );
        assert!(
            footer_w > 200.0,
            "rail footer button should stay full-width rail nav, got {footer_w}"
        );
        assert_eq!(top_h, size::ROW);
        assert_eq!(footer_h, size::ROW);
    }

    #[test]
    fn client_done_and_idle_status_marks_have_distinct_colors() {
        fn mark_view(name: &&'static str, _: &mut Cx<&'static str>) -> El {
            let theme = Theme::heiko();
            row().items_start().child(
                named_mark(name, &theme)
                    .unwrap_or_else(|| panic!("missing mark {name}"))
                    .key("mark"),
            )
        }

        let capture = |name: &'static str| {
            let mut runtime = Runtime::new(
                name,
                mark_view,
                (64.0, 64.0),
                Env::new(true, 1.0),
            );
            runtime.frame(0.0);
            runtime
                .capture_subtree_pixels("mark")
                .unwrap()
                .to_rgba()
                .unwrap()
                .2
        };

        let done_pixels = capture("done");
        let idle_pixels = capture("stopped");
        assert_ne!(
            done_pixels, idle_pixels,
            "done (State::Met) mark must visually differ from stopped (State::Idle)"
        );
        let has_green = done_pixels.as_chunks::<4>().0.iter().any(|rgba| {
            rgba[3] > 200 && rgba[1] > rgba[0] + 20 && rgba[1] > rgba[2] + 20
        });
        assert!(
            has_green,
            "done (State::Met) mark should render with green fill"
        );
    }

    #[test]
    fn client_spinner_icon_animates_and_matches_agent_icon_button_height() {
        struct RailState {
            registry: Registry<Target>,
            mount: MountId,
            bindings: BTreeMap<BindingRef, LocalControl>,
            plan: Plan,
        }

        fn rail_view(state: &RailState, cx: &mut Cx<RailState>) -> El {
            test_draw(
                &state.registry,
                state.mount,
                &state.bindings,
                Rc::new(|_: &mut RailState, _, _| {}),
                cx.window_size().0,
            )
            .render(&state.plan)
            .unwrap()
            .view
        }

        let build_state = |icon: &str| {
            let mut registry = Registry::default();
            let mount = registry.mount(owner("rail")).unwrap();
            let key = LocalControl {
                key: NodeKey("open".to_owned()),
                entity: Some(RecordId::new("agent-1")),
            };
            registry
                .paint(
                    mount,
                    [(
                        key.clone(),
                        Target {
                            id: "a",
                            revision: "1",
                        },
                    )],
                )
                .unwrap();
            let bindings = BTreeMap::from([(BindingRef(1), key)]);
            let plan = Plan::new(
                Node::Split {
                    width: 220,
                    side: SplitSide::Left,
                    rail: Box::new(Node::Row {
                        key: Some(NodeKey("row".to_owned())),
                        children: vec![Node::Styled {
                            style: Style {
                                icon: Some(icon.to_owned()),
                                grow: Some(true),
                                selected: Some(true),
                                ..Default::default()
                            },
                            content: Box::new(Node::Button {
                                key: NodeKey("open".to_owned()),
                                label: "CEO".to_owned(),
                                binding: BindingRef(1),
                            }),
                        }],
                    }),
                    content: Box::new(Node::Text {
                        key: None,
                        text: "Main".to_owned(),
                    }),
                },
                Limits::default(),
            )
            .unwrap();
            RailState {
                registry,
                mount,
                bindings,
                plan,
            }
        };

        let run_frame = |icon: &'static str| {
            let mut runtime = Runtime::new(
                build_state(icon),
                rail_view,
                (960.0, 400.0),
                Env::new(true, 1.0),
            );
            heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
            let wants_next = runtime.frame(0.0);
            let btn_h = runtime
                .elements()
                .iter()
                .find(|el| el.label.as_deref() == Some("CEO"))
                .expect("CEO button")
                .rect[3];
            (wants_next, btn_h)
        };

        let (idle_animates, idle_h) = run_frame("agent");
        let (working_animates, working_h) = run_frame("spinner");

        assert!(
            !idle_animates,
            "static agent icon should not request frames"
        );
        assert!(
            working_animates,
            "spinner icon must render animated working_spinner requesting frames"
        );
        assert_eq!(
            idle_h, working_h,
            "spinner and agent icon must produce identical sidebar row heights"
        );
    }

    #[test]
    fn client_ghost_selected_button_renders_raised_pill_fill() {
        for grow in [None, Some(true)] {
            let mut registry = Registry::<Target>::default();
            let mount = registry.mount(owner("ghost")).unwrap();
            let sel_ctrl = LocalControl {
                key: NodeKey("sel".into()),
                entity: None,
            };
            let unsel_ctrl = LocalControl {
                key: NodeKey("unsel".into()),
                entity: None,
            };
            registry
                .paint(
                    mount,
                    [
                        (
                            sel_ctrl.clone(),
                            Target {
                                id: "sel",
                                revision: "r1",
                            },
                        ),
                        (
                            unsel_ctrl.clone(),
                            Target {
                                id: "unsel",
                                revision: "r1",
                            },
                        ),
                    ],
                )
                .unwrap();
            let sel_id =
                control_id(&registry.control_key(mount, &sel_ctrl).unwrap());
            let unsel_id =
                control_id(&registry.control_key(mount, &unsel_ctrl).unwrap());
            let bindings = BTreeMap::from([
                (BindingRef(1), sel_ctrl),
                (BindingRef(2), unsel_ctrl),
            ]);
            let plan = Plan::new(
                Node::Stack {
                    key: None,
                    children: vec![
                        Node::Row {
                            key: None,
                            children: vec![Node::Styled {
                                style: Style {
                                    variant: Some(ButtonVariant::Ghost),
                                    selected: Some(true),
                                    grow,
                                    ..Style::default()
                                },
                                content: Box::new(Node::Button {
                                    key: NodeKey("sel".into()),
                                    label: "Details".into(),
                                    binding: BindingRef(1),
                                }),
                            }],
                        },
                        Node::Row {
                            key: None,
                            children: vec![Node::Styled {
                                style: Style {
                                    variant: Some(ButtonVariant::Ghost),
                                    selected: Some(false),
                                    grow,
                                    ..Style::default()
                                },
                                content: Box::new(Node::Button {
                                    key: NodeKey("unsel".into()),
                                    label: "Details".into(),
                                    binding: BindingRef(2),
                                }),
                            }],
                        },
                    ],
                },
                Limits::default(),
            )
            .unwrap();
            let mut runtime = Runtime::new(
                StaticPlanFixture {
                    registry,
                    mount,
                    bindings,
                    plan,
                    width: 400.0,
                },
                static_plan_view,
                (400.0, 200.0),
                Env::new(true, 1.0),
            );
            heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
            runtime.frame(0.0);
            let (_, _, sel_px) = runtime
                .capture_subtree_pixels(&sel_id)
                .unwrap()
                .to_rgba()
                .unwrap();
            let (_, _, unsel_px) = runtime
                .capture_subtree_pixels(&unsel_id)
                .unwrap()
                .to_rgba()
                .unwrap();
            assert_ne!(
                sel_px, unsel_px,
                "selected ghost button (grow={grow:?}) must render raised pill fill"
            );
            let opaque_count = sel_px
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|rgba| rgba[3] > 200)
                .count();
            let total_px = sel_px.len() / 4;
            assert!(
                opaque_count * 2 > total_px,
                "selected ghost button (grow={grow:?}) should have opaque raised background fill"
            );
        }
    }

    #[test]
    fn client_rail_segmented_sizes_to_content_and_caption_wraps() {
        let mut registry = Registry::<Target>::default();
        let mount = registry.mount(owner("rail-primitives")).unwrap();
        let off_ctrl = LocalControl {
            key: NodeKey("seg-off".into()),
            entity: None,
        };
        let on_ctrl = LocalControl {
            key: NodeKey("seg-on".into()),
            entity: None,
        };
        registry
            .paint(
                mount,
                [
                    (
                        off_ctrl.clone(),
                        Target {
                            id: "off",
                            revision: "r1",
                        },
                    ),
                    (
                        on_ctrl.clone(),
                        Target {
                            id: "on",
                            revision: "r1",
                        },
                    ),
                ],
            )
            .unwrap();
        let off_id =
            control_id(&registry.control_key(mount, &off_ctrl).unwrap());
        let on_id = control_id(&registry.control_key(mount, &on_ctrl).unwrap());
        let bindings = BTreeMap::from([
            (BindingRef(1), off_ctrl),
            (BindingRef(2), on_ctrl),
        ]);
        let long_caption = "Checks each repository before landing changes to keep branches clean and verifiable.";
        let plan = Plan::new(
            Node::Header {
                header: Box::new(Node::Row {
                    key: None,
                    children: vec![Node::Styled {
                        style: Style {
                            text: Some(TextHierarchy::Caption),
                            ..Style::default()
                        },
                        content: Box::new(Node::Text {
                            key: None,
                            text: "Workspace / Models".into(),
                        }),
                    }],
                }),
                content: Box::new(Node::Split {
                    width: 244,
                    side: SplitSide::Left,
                    rail: Box::new(Node::Stack {
                        key: None,
                        children: vec![
                            Node::Styled {
                                style: Style {
                                    surface: Some(Surface::Segmented),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Row {
                                    key: None,
                                    children: vec![
                                        Node::Styled {
                                            style: Style {
                                                variant: Some(
                                                    ButtonVariant::Segment,
                                                ),
                                                selected: Some(true),
                                                ..Style::default()
                                            },
                                            content: Box::new(Node::Button {
                                                key: NodeKey("seg-off".into()),
                                                label: "Off".into(),
                                                binding: BindingRef(1),
                                            }),
                                        },
                                        Node::Styled {
                                            style: Style {
                                                variant: Some(
                                                    ButtonVariant::Segment,
                                                ),
                                                selected: Some(false),
                                                ..Style::default()
                                            },
                                            content: Box::new(Node::Button {
                                                key: NodeKey("seg-on".into()),
                                                label: "On".into(),
                                                binding: BindingRef(2),
                                            }),
                                        },
                                    ],
                                }),
                            },
                            Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Caption),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: long_caption.into(),
                                }),
                            },
                        ],
                    }),
                    content: Box::new(Node::Text {
                        key: None,
                        text: "Main".into(),
                    }),
                }),
            },
            Limits::default(),
        )
        .unwrap();
        let mut runtime = Runtime::new(
            StaticPlanFixture {
                registry,
                mount,
                bindings,
                plan,
                width: 1200.0,
            },
            static_plan_view,
            (1200.0, 600.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);
        let elements = runtime.elements();
        let off_rect = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(off_id.as_str()))
            .unwrap()
            .rect;
        let on_rect = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(on_id.as_str()))
            .unwrap()
            .rect;
        let seg_span = (on_rect[0] + on_rect[2]) - off_rect[0];
        assert!(
            seg_span < 160.0,
            "segmented control in rail should size to content, got span {seg_span}"
        );
        let rail_caption = elements
            .iter()
            .find(|el| el.text.as_deref() == Some(long_caption))
            .unwrap();
        assert!(
            rail_caption.rect[2] <= 244.0,
            "rail caption must fit inside rail width, got {}",
            rail_caption.rect[2]
        );
        assert!(
            rail_caption.rect[3] > Type::CAPTION.size * 2.0,
            "rail caption should wrap across multiple lines, got height {}",
            rail_caption.rect[3]
        );
        let header_caption = elements
            .iter()
            .find(|el| el.text.as_deref() == Some("Workspace / Models"))
            .unwrap();
        assert!(
            header_caption.rect[3] < Type::SMALL.size * 2.0,
            "header caption must stay single-line, got height {}",
            header_caption.rect[3]
        );
    }

    struct ChatRailFixture {
        registry: Registry<Target>,
        mount: MountId,
        bindings: BTreeMap<BindingRef, LocalControl>,
        messages: Vec<String>,
        stick_bottom: bool,
    }

    fn chat_rail_view(
        state: &ChatRailFixture,
        _: &mut Cx<ChatRailFixture>,
    ) -> El {
        let mount_token = MountToken(1);
        let body = Node::Styled {
            style: Style {
                spacing: Some(Spacing::None),
                stick_bottom: Some(state.stick_bottom),
                ..Style::default()
            },
            content: Box::new(Node::Stack {
                key: Some(NodeKey("team-chat-milo".into())),
                children: vec![Node::Mount {
                    key: NodeKey("native/team-chat-body".into()),
                    token: mount_token,
                }],
            }),
        };
        let panel = Node::Footer {
            footer: Box::new(Node::Text {
                key: None,
                text: "Composer".into(),
            }),
            content: Box::new(Node::Header {
                header: Box::new(Node::Text {
                    key: None,
                    text: "Chat with Milo".into(),
                }),
                content: Box::new(body),
            }),
        };
        let plan = Plan::new(
            Node::Split {
                width: 324,
                side: SplitSide::Right,
                rail: Box::new(panel),
                content: Box::new(Node::Text {
                    key: None,
                    text: "Workspace".into(),
                }),
            },
            Limits::default(),
        )
        .unwrap();
        let messages = &state.messages;
        Draw {
            preserve_focus: None,
            on_virtual_range: None,
            virtual_scroll: None,
            palette: &Palette::HEIKO,
            registry: &state.registry,
            mount: state.mount,
            bindings: &state.bindings,
            on_press: Rc::new(|_: &mut ChatRailFixture, _, _| {}),
            is_open: None,
            child: &|token| {
                (token == mount_token).then(|| {
                    col()
                        .key("team-chat-transcript")
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(2.0))
                        .children(messages.iter().enumerate().map(
                            |(i, msg)| {
                                rune::text(msg.clone())
                                    .key(format!("msg-{i}"))
                                    .h(48.0)
                                    .w_full()
                            },
                        ))
                })
            },
            compact: false,
            width: 1200.0,
        }
        .render(&plan)
        .unwrap()
        .view
    }

    #[test]
    fn pane_body_stick_bottom_follows_new_messages_and_respects_scroll_up() {
        let mut registry = Registry::default();
        let mount = registry.mount(owner("chat-rail")).unwrap();
        let scroll_key = "client-pane-scroll-team-chat-milo";
        let initial: Vec<String> =
            (0..15).map(|i| format!("Message {i}")).collect();
        let mut runtime = Runtime::new(
            ChatRailFixture {
                registry,
                mount,
                bindings: BTreeMap::new(),
                messages: initial,
                stick_bottom: true,
            },
            chat_rail_view,
            (1200.0, 400.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);
        assert_eq!(
            runtime.scroll_pinned(scroll_key),
            Some(true),
            "chat rail should open pinned to the bottom"
        );
        assert_eq!(
            runtime.scroll_at_bottom(scroll_key),
            Some(true),
            "chat rail should start at the bottom when overflowing"
        );

        // Appending new messages / streamed deltas keeps the rail at the bottom.
        runtime.update(|state, _| {
            state.messages.push("Streamed reply 1".into());
            state.messages.push("Streamed reply 2".into());
        });
        runtime.frame(0.016);
        assert_eq!(
            runtime.scroll_pinned(scroll_key),
            Some(true),
            "appending messages while pinned must keep stick_bottom pinned"
        );
        assert_eq!(
            runtime.scroll_at_bottom(scroll_key),
            Some(true),
            "appending messages while pinned must keep viewport at the bottom"
        );

        // Scrolling up detaches from the bottom and stays put on later arrivals.
        let scroll_rect = runtime
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some(scroll_key))
            .expect("chat rail scroll container")
            .rect;
        let cx = scroll_rect[0] + scroll_rect[2] * 0.5;
        let cy = scroll_rect[1] + scroll_rect[3] * 0.5;
        runtime.wheel_xy(cx, cy, 0.0, 120.0);
        runtime.frame(0.016);
        assert_eq!(
            runtime.scroll_pinned(scroll_key),
            Some(false),
            "scrolling up must detach stick_bottom"
        );
        assert_eq!(
            runtime.scroll_at_bottom(scroll_key),
            Some(false),
            "scrolling up must move away from the bottom"
        );

        runtime.update(|state, _| {
            state.messages.push("Reply while reading history".into());
        });
        runtime.frame(0.016);
        assert_eq!(
            runtime.scroll_pinned(scroll_key),
            Some(false),
            "new messages must not re-pin while user is scrolled up"
        );
        assert_eq!(
            runtime.scroll_at_bottom(scroll_key),
            Some(false),
            "new messages must not snap back to bottom while scrolled up"
        );
    }

    #[hegel::test(test_cases = 24)]
    fn pane_body_stick_bottom_property(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let stick_bottom = tc.draw(gs::booleans());
        let initial_count =
            tc.draw(gs::integers::<usize>().min_value(10).max_value(20));
        let appends = tc.draw(
            gs::vecs(gs::integers::<usize>().min_value(1).max_value(4))
                .min_size(1)
                .max_size(4),
        );

        let mut registry = Registry::default();
        let mount = registry.mount(owner("chat-rail-prop")).unwrap();
        let scroll_key = "client-pane-scroll-team-chat-milo";
        let initial: Vec<String> =
            (0..initial_count).map(|i| format!("Line {i}")).collect();
        let mut runtime = Runtime::new(
            ChatRailFixture {
                registry,
                mount,
                bindings: BTreeMap::new(),
                messages: initial,
                stick_bottom,
            },
            chat_rail_view,
            (1200.0, 360.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);

        if stick_bottom {
            assert_eq!(runtime.scroll_pinned(scroll_key), Some(true));
            assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(true));
        } else {
            assert_eq!(runtime.scroll_pinned(scroll_key), Some(false));
            assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(false));
        }

        for batch in appends {
            runtime.update(|state, _| {
                let start = state.messages.len();
                for offset in 0..batch {
                    state.messages.push(format!("Appended {}", start + offset));
                }
            });
            runtime.frame(0.016);
            if stick_bottom {
                assert_eq!(runtime.scroll_pinned(scroll_key), Some(true));
                assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(true));
            } else {
                assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(false));
            }
        }
    }

    #[test]
    fn phone_row_growing_mono_subject_does_not_overlap_receipt_or_overflow() {
        let mut registry = Registry::default();
        let mount = registry.mount(owner("tool-row-phone")).unwrap();
        let subject = "crates/heiko-ai/src/retry_policy_with_very_long_command_arguments --glob '*.rs' --context 3";
        let receipt = "142 lines";
        let plan = Plan::new(
            Node::Styled {
                style: Style {
                    align: Some(Alignment::Center),
                    spacing: Some(Spacing::Small),
                    ..Style::default()
                },
                content: Box::new(Node::Row {
                    key: None,
                    children: vec![
                        Node::Styled {
                            style: Style {
                                align: Some(Alignment::Center),
                                spacing: Some(Spacing::Small),
                                grow: Some(true),
                                ..Style::default()
                            },
                            content: Box::new(Node::Row {
                                key: None,
                                children: vec![
                                    Node::Styled {
                                        style: Style {
                                            text: Some(TextHierarchy::Mono),
                                            ..Style::default()
                                        },
                                        content: Box::new(Node::Text {
                                            key: None,
                                            text: "grep".into(),
                                        }),
                                    },
                                    Node::Styled {
                                        style: Style {
                                            text: Some(TextHierarchy::Mono),
                                            grow: Some(true),
                                            ..Style::default()
                                        },
                                        content: Box::new(Node::Text {
                                            key: None,
                                            text: subject.into(),
                                        }),
                                    },
                                ],
                            }),
                        },
                        Node::Styled {
                            style: Style {
                                align: Some(Alignment::Center),
                                spacing: Some(Spacing::Small),
                                ..Style::default()
                            },
                            content: Box::new(Node::Row {
                                key: None,
                                children: vec![Node::Styled {
                                    style: Style {
                                        text: Some(TextHierarchy::Caption),
                                        ..Style::default()
                                    },
                                    content: Box::new(Node::Text {
                                        key: None,
                                        text: receipt.into(),
                                    }),
                                }],
                            }),
                        },
                    ],
                }),
            },
            Limits::default(),
        )
        .unwrap();

        let width = 390.0;
        let mut runtime = Runtime::new(
            StaticPlanFixture {
                registry,
                mount,
                bindings: BTreeMap::new(),
                plan,
                width,
            },
            static_plan_view,
            (width, 200.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);

        let elements = runtime.elements();
        let subject_rect = elements
            .iter()
            .find(|el| el.text.as_deref() == Some(subject))
            .expect("mono subject text")
            .rect;
        let receipt_rect = elements
            .iter()
            .find(|el| el.text.as_deref() == Some(receipt))
            .expect("trailing receipt text")
            .rect;

        assert!(
            subject_rect[2] > 0.0,
            "subject must keep positive width, got {subject_rect:?}"
        );
        assert!(
            subject_rect[0] + subject_rect[2] <= receipt_rect[0] + 0.5,
            "mono subject {subject_rect:?} must not overlap trailing receipt {receipt_rect:?}"
        );
        assert!(
            receipt_rect[0] + receipt_rect[2] <= width + 0.5,
            "trailing receipt {receipt_rect:?} must stay within {width}px viewport"
        );
    }

    #[test]
    fn disclosure_and_drawer_toggle_interactively_in_plugin_view() {
        use heiko_ui_plugin::tree::{Act, Node as PluginNode, PieceSource};
        use serde_json::json;

        struct InteractiveFixture {
            root: Node,
            bindings: BTreeMap<u64, Act>,
            open: BTreeMap<String, bool>,
            actions: Vec<String>,
        }

        fn view(
            state: &InteractiveFixture,
            _: &mut Cx<InteractiveFixture>,
        ) -> El {
            let open_map = &state.open;
            PluginView {
                owner: Owner {
                    window: 1,
                    surface: "plugin-interactive".into(),
                    package: PackageId::new("test-plugin"),
                    contribution: ContributionId::new("page"),
                    workspace: None,
                },
                root: state.root.clone(),
                bindings: &state.bindings,
                on_press: Rc::new(
                    |s: &mut InteractiveFixture, act: &Act, _tx| match act {
                        Act::UiToggle { key, default } => {
                            let cur =
                                s.open.get(key).copied().unwrap_or(*default);
                            s.open.insert(key.clone(), !cur);
                        }
                        Act::Plugin { action, .. } => {
                            s.actions.push(action.clone());
                        }
                        _ => {}
                    },
                ),
                input: &|_, _, _| None,
                child: &|_| None,
                is_open: Some(&|key: &NodeKey| open_map.get(&key.0).copied()),
                compact: false,
                width: 600.0,
            }
            .render()
            .expect("plugin view renders")
        }

        let piece = json!({
            "piece": "stack",
            "children": [
                {
                    "piece": "disclosure",
                    "title": "Completed (1)",
                    "open": false,
                    "children": [
                        { "piece": "text", "text": "Finished task body" }
                    ]
                },
                {
                    "piece": "drawer",
                    "trigger": "Inspect deal",
                    "title": "Deal details",
                    "kind": "plain",
                    "children": [
                        { "piece": "text", "text": "Drawer body text" },
                        { "piece": "button", "label": "Mark won", "action": "win" }
                    ]
                }
            ]
        });
        let source = PieceSource {
            plugin: "crm",
            action_prefix: "luau/",
            map_link: None,
            app_credentials: false,
            submit_action: None,
        };
        let PluginNode::Plan { root, bindings, .. } =
            PluginNode::lower(&piece, Some(&source))
        else {
            panic!("expected lowered plan");
        };

        let mut rt = Runtime::new(
            InteractiveFixture {
                root,
                bindings,
                open: BTreeMap::new(),
                actions: Vec::new(),
            },
            view,
            (600.0, 500.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut rt);
        rt.frame(0.0);

        let has_text = |rt: &Runtime<InteractiveFixture>, needle: &str| {
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some(needle))
        };
        let click_label = |rt: &mut Runtime<InteractiveFixture>,
                           label: &str| {
            let key = rt
                .elements()
                .into_iter()
                .find(|el| {
                    el.role == "button" && el.label.as_deref() == Some(label)
                })
                .unwrap_or_else(|| panic!("button {label:?} not found"))
                .key
                .expect("button key");
            rt.click(&key);
            rt.settle_all();
            rt.frame(0.016);
        };

        // Initially closed: neither disclosure body nor drawer sheet is shown.
        assert!(!has_text(&rt, "Finished task body"));
        assert!(!has_text(&rt, "Drawer body text"));

        // Click disclosure header -> expands body; click again -> collapses.
        click_label(&mut rt, "Completed (1)");
        assert!(
            has_text(&rt, "Finished task body"),
            "after 1st click: open={:?}",
            rt.state.open
        );
        click_label(&mut rt, "Completed (1)");
        assert!(
            !has_text(&rt, "Finished task body"),
            "after 2nd click: open={:?}, els={:?}",
            rt.state.open,
            rt.elements()
                .iter()
                .filter_map(|e| e.text.as_deref().or(e.label.as_deref()))
                .collect::<Vec<_>>()
        );

        // Click drawer trigger -> opens sheet, nested button works, Close dismisses.
        click_label(&mut rt, "Inspect deal");
        assert!(has_text(&rt, "Deal details"));
        assert!(has_text(&rt, "Drawer body text"));
        click_label(&mut rt, "Mark won");
        assert_eq!(rt.state.actions, vec!["luau/crm/win"]);
        click_label(&mut rt, "Close");
        assert!(!has_text(&rt, "Drawer body text"));
    }
}
