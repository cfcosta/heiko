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
    binding::{ControlKey, Handle, LocalControl, MountId, Registry},
    plan::{
        Alignment,
        BindingRef,
        GraphTone,
        MountToken,
        Node,
        NodeKey,
        Plan,
        Spacing,
        Style,
        TextHierarchy,
        VirtualList,
        graph_control_key,
    },
};
use heiko_ui_data::theme::{Palette, Type, radius, size};
use heiko_ui_plugin::tree::{GraphNode, Tone};
use rune::{Cursor, El, Tx, col, el, row, text};

use crate::{
    render::draw_badge_with_ink,
    style::{sp, to_rune_color, to_text_style, tone_color},
    widgets::draw_graph_layout,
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

pub type OnPress<S> = Rc<dyn Fn(&mut S, Handle, &mut Tx)>;
pub type VirtualScroll<'a> = dyn Fn(&NodeKey, &VirtualList, El) -> El + 'a;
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
    pub on_virtual_range: Option<OnVirtualRange>,
    pub virtual_scroll: Option<&'a VirtualScroll<'a>>,
    pub compact: bool,
    pub width: f32,
}

pub struct Frame {
    pub view: El,
    pub controls: BTreeMap<String, Handle>,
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
        let view = self.node(plan.root(), &mut controls, input, shortcuts)?;
        Ok(Frame { view, controls })
    }

    fn node(
        &self,
        node: &Node,
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let defaults = Style::default();
        let (node, style, styled) = match node {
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
                let hierarchy = style.text.unwrap_or(TextHierarchy::Body);
                let kind = match hierarchy {
                    TextHierarchy::Caption => Type::CAPTION,
                    TextHierarchy::Body => Type::BODY,
                    TextHierarchy::Heading => Type::HEADING,
                };
                let quiet = to_rune_color(palette.text);
                let view = text(label.clone())
                    .font(to_text_style(kind))
                    .color(tint(quiet).unwrap_or(quiet))
                    .wrap_anywhere()
                    .shrink();
                if hierarchy == TextHierarchy::Heading {
                    view.role("heading").level(2)
                } else {
                    view
                }
            }
            Node::Badge { text, hot, .. } => draw_badge_with_ink(
                text,
                *hot,
                palette,
                tint(to_rune_color(palette.text_soft)),
            ),
            Node::Row { children, .. } => self.layout(
                row().items_center(),
                style,
                children,
                controls,
                input,
                shortcuts,
            )?,
            Node::Stack { children, .. } => {
                self.layout(col(), style, children, controls, input, shortcuts)?
            }
            Node::Header {
                header: bar,
                content,
            }
            | Node::Footer {
                footer: bar,
                content,
            } => {
                let bar = self
                    .node(bar, controls, input, shortcuts)?
                    .w_full()
                    .shrink_by(0.);
                let content = self
                    .node(content, controls, input, shortcuts)?
                    .w_full()
                    .h(0.)
                    .min_h(0.)
                    .grow(1.);
                let children = if matches!(node, Node::Footer { .. }) {
                    [content, bar]
                } else {
                    [bar, content]
                };
                col()
                    .w_full()
                    .h_full()
                    .min_w(0.)
                    .min_h(0.)
                    .children(children)
            }
            Node::Split {
                width,
                rail,
                content,
            } => {
                let rail = self.node(rail, controls, input, shortcuts)?;
                let content = self.node(content, controls, input, shortcuts)?;
                let width = f32::from(*width).min(self.width * 0.45);
                row()
                    .w_full()
                    .h_full()
                    .min_w(0.)
                    .min_h(0.)
                    .child(
                        col()
                            .key("client-split-rail")
                            .w(width)
                            .h_full()
                            .min_w(0.)
                            .min_h(0.)
                            .shrink_by(0.)
                            .child(rail.w_full().h_full().min_w(0.).min_h(0.)),
                    )
                    .child(
                        col()
                            .key("client-split-content")
                            .w(0.)
                            .h_full()
                            .min_w(0.)
                            .min_h(0.)
                            .grow(1.)
                            .child(
                                content.w_full().h_full().min_w(0.).min_h(0.),
                            ),
                    )
            }
            Node::VirtualList { key, list } => {
                self.virtual_list(key, list, controls, input, shortcuts)?
            }
            Node::Input { key, label, .. } => {
                input(key, label).ok_or_else(|| {
                    "client text field has no native binding".to_owned()
                })?
            }
            Node::Mount { token, .. } => {
                (self.child)(*token).ok_or_else(|| {
                    "client plan requested an unavailable child".to_owned()
                })?
            }
            Node::Graph {
                key,
                height,
                nodes,
                edges,
            } => {
                let mut actions = BTreeMap::new();
                let mut points = Vec::with_capacity(nodes.len());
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
                    points.push(GraphNode {
                        id: node.id.0.clone(),
                        label: Some(node.label.clone()),
                        x: node.x.into(),
                        y: node.y.into(),
                        tone: graph_tone(node.tone),
                        focus: node.focus,
                        to: None,
                    });
                }
                let edges = edges
                    .iter()
                    .map(|[from, to]| (from.0.clone(), to.0.clone()))
                    .collect::<Vec<_>>();
                draw_graph_layout(
                    f32::from(*height),
                    &points,
                    &edges,
                    self.width,
                    palette,
                    true,
                    |_, node, item| {
                        let Some((id, handle)) = actions.get(&node.id) else {
                            return item.key(format!("graph-node-{}", node.id));
                        };
                        let handle = *handle;
                        let press = Rc::clone(&self.on_press);
                        let hint = shortcuts(handle);
                        with_shortcut(
                            item.key(id.clone())
                                .role("button")
                                .label(
                                    node.label.clone().expect(
                                        "client graph labels are required",
                                    ),
                                )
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
                let quiet = to_rune_color(if disabled {
                    palette.muted
                } else {
                    palette.text
                });
                let ink = if disabled {
                    quiet
                } else {
                    tint(quiet).unwrap_or(quiet)
                };
                let label_text = text(label.clone())
                    .font(to_text_style(Type::LABEL))
                    .color(ink);
                let label_text = if styled {
                    label_text.wrap_anywhere().shrink()
                } else {
                    label_text.truncate()
                };
                let mut button = el()
                    .key(id)
                    .role("button")
                    .label(
                        style.accessible_name.as_ref().unwrap_or(label).clone(),
                    )
                    .min_h(if self.compact {
                        size::BUTTON_TOUCH
                    } else {
                        size::BUTTON
                    })
                    .min_w(0.0)
                    .px(sp(3.0))
                    .center()
                    .radius(radius::CONTROL)
                    .fill(to_rune_color(if style.selected == Some(true) {
                        palette.selected
                    } else {
                        palette.card
                    }))
                    .border(size::LINE, to_rune_color(palette.border_strong))
                    .child(label_text);

                if let Some(selected) = style.selected {
                    button = button.checked(selected).focus_selected(selected);
                }
                if let Some(handle) = handle {
                    if self.preserve_focus.is_some_and(|test| test(handle)) {
                        button = button
                            .keyboard_focus_only()
                            .preserve_focus_on_press(true);
                    }
                    let press = Rc::clone(&self.on_press);
                    button = with_shortcut(
                        button
                            .focusable(true)
                            .press_on_return()
                            .cursor(Cursor::Pointer)
                            .hover_fill(to_rune_color(palette.raised))
                            .on_press_tx::<S>(move |state, tx| {
                                press(state, handle, tx)
                            }),
                        shortcuts(handle),
                    );
                } else {
                    button = button.disabled(true);
                }
                button
            }
        })
    }

    fn virtual_list(
        &self,
        key: &NodeKey,
        list: &VirtualList,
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
        let rows = list
            .rows
            .iter()
            .map(|row| {
                let view =
                    self.node(&row.content, controls, input, shortcuts)?;
                Ok((
                    row.id.clone(),
                    format!("item:{}", row.id.0),
                    col()
                        .role("listitem")
                        .h(height)
                        .min_h(height)
                        .max_h(height)
                        .shrink_by(0.0)
                        .w_full()
                        .clip_rounded(0.0)
                        .child(view),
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

    fn layout(
        &self,
        layout: El,
        style: &Style,
        children: &[Node],
        controls: &mut BTreeMap<String, Handle>,
        input: &InputView<'_>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let layout = match style.align {
            None => layout,
            Some(Alignment::Start) => layout.items_start(),
            Some(Alignment::Center) => layout.items_center(),
            Some(Alignment::End) => layout.items_end(),
        };
        let gap = match style.spacing.unwrap_or(Spacing::Normal) {
            Spacing::None => 0.0,
            Spacing::Small => 1.0,
            Spacing::Normal => 2.0,
            Spacing::Large => 4.0,
        };
        let children = children
            .iter()
            .map(|node| self.node(node, controls, input, shortcuts))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(layout.gap(sp(gap)).min_w(0.0).children(children))
    }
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

fn with_shortcut(element: El, hint: Option<String>) -> El {
    match hint {
        Some(hint) => element.shortcut_hint(hint),
        None => element,
    }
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
            project: Some("garden".to_owned()),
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

    fn view(state: &Test, cx: &mut Cx<Test>) -> El {
        let (plan, bindings) = plan(state.reversed);
        let render = |surface, mount| {
            Draw {
                preserve_focus: None,
                on_virtual_range: None,
                virtual_scroll: None,
                palette: &Palette::HEIKO,
                registry: &state.registry,
                mount,
                bindings: &bindings,
                on_press: Rc::new(move |state: &mut Test, handle, _| {
                    if let Some(target) =
                        state.registry.resolve(&owner(surface), handle)
                    {
                        state.received.push(target.clone());
                    }
                }),
                child: &|_| None,
                compact: cx.window_size().0 < 720.0,
                width: cx.window_size().0,
            }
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
        let result = Draw {
            preserve_focus: None,
            on_virtual_range: None,
            virtual_scroll: None,
            palette: &Palette::HEIKO,
            registry: &registry,
            mount,
            bindings: &bindings,
            on_press: Rc::new(|_: &mut (), _, _| {}),
            child: &|_| None,
            compact: false,
            width: 800.0,
        }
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
            height: 16,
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
        Draw {
            preserve_focus: None,
            on_virtual_range: None,
            virtual_scroll: None,
            palette: &Palette::HEIKO,
            registry: &state.registry,
            mount: state.mount,
            bindings: &state.bindings,
            on_press: Rc::new(|state, handle, _| graph_press(state, handle)),
            child: &|_| None,
            compact: state.width < 720.0,
            width: state.width,
        }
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
                .chunks_exact(4)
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
            assert_eq!(runtime.state.received, [target_a.clone()]);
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
        let result = Draw::<(), _> {
            preserve_focus: None,
            on_virtual_range: None,
            virtual_scroll: None,
            palette: &Palette::HEIKO,
            registry: &registry,
            mount,
            bindings: &BTreeMap::new(),
            on_press: Rc::new(|_, _, _| panic!("an invalid frame cannot act")),
            child: &|_| None,
            compact: true,
            width: 390.0,
        }
        .render(&valid);
        assert!(
            matches!(result, Err(error) if error.contains("no matching binding"))
        );
    }
}
