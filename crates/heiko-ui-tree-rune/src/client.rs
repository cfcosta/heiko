//! Renders client plans whose live actions are supplied by the native registry.

use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    rc::Rc,
    sync::LazyLock,
};

use heiko_ui_client::{
    binding::{ControlKey, Handle, LocalControl, MountId, Registry},
    plan::{BindingRef, MountToken, Node, Plan},
};
use heiko_ui_data::theme::{Palette, Type, radius, size};
use rune::{Cursor, El, col, el, row, text};

use crate::{
    render::draw_badge,
    style::{sp, to_rune_color, to_text_style},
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

pub type OnPress<S> = Rc<dyn Fn(&mut S, Handle)>;

pub struct Draw<'a, S, T> {
    pub palette: &'a Palette,
    pub registry: &'a Registry<T>,
    pub mount: MountId,
    pub bindings: &'a BTreeMap<BindingRef, LocalControl>,
    pub on_press: OnPress<S>,
    pub child: &'a dyn Fn(MountToken) -> Option<El>,
    pub compact: bool,
}

pub struct Frame {
    pub view: El,
    pub controls: BTreeMap<String, Handle>,
}

impl<S: 'static, T: Eq> Draw<'_, S, T> {
    pub fn render(&self, plan: &Plan) -> Result<Frame, String> {
        let mut controls = BTreeMap::new();
        let view = self.node(plan.root(), &mut controls)?;
        Ok(Frame { view, controls })
    }

    fn node(
        &self,
        node: &Node,
        controls: &mut BTreeMap<String, Handle>,
    ) -> Result<El, String> {
        let palette = self.palette;
        Ok(match node {
            Node::Text { text: label, .. } => text(label.clone())
                .font(to_text_style(Type::BODY))
                .color(to_rune_color(palette.text))
                .wrap_anywhere()
                .shrink(),
            Node::Badge { text, hot, .. } => draw_badge(text, *hot, palette),
            Node::Row { children, .. } => row()
                .gap(sp(2.0))
                .items_center()
                .min_w(0.0)
                .children(self.children(children, controls)?),
            Node::Stack { children, .. } => col()
                .gap(sp(2.0))
                .min_w(0.0)
                .children(self.children(children, controls)?),
            Node::Mount { token, .. } => {
                (self.child)(*token).ok_or_else(|| {
                    "client plan requested an unavailable child".to_owned()
                })?
            }
            Node::Button {
                key,
                label,
                binding,
            } => {
                let local = self
                    .bindings
                    .get(binding)
                    .filter(|local| &local.key == key)
                    .ok_or_else(|| {
                        "client button has no matching binding".to_owned()
                    })?;
                let identity = self
                    .registry
                    .control_key(self.mount, local)
                    .ok_or_else(|| {
                        "client button belongs to an inactive mount".to_owned()
                    })?;
                let handle = self
                    .registry
                    .handle(self.mount, local)
                    .expect("live control");
                let id = control_id(&identity);
                if controls.insert(id.clone(), handle).is_some() {
                    return Err(
                        "client frame repeats a native control".to_owned()
                    );
                }
                let press = Rc::clone(&self.on_press);
                el().key(id)
                    .role("button")
                    .label(label.clone())
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .min_h(if self.compact {
                        size::BUTTON_TOUCH
                    } else {
                        size::BUTTON
                    })
                    .px(sp(3.0))
                    .center()
                    .radius(radius::CONTROL)
                    .fill(to_rune_color(palette.card))
                    .border(size::LINE, to_rune_color(palette.border_strong))
                    .hover_fill(to_rune_color(palette.raised))
                    .child(
                        text(label.clone())
                            .font(to_text_style(Type::LABEL))
                            .color(to_rune_color(palette.text))
                            .truncate(),
                    )
                    .on_press::<S>(move |state| press(state, handle))
            }
        })
    }

    fn children(
        &self,
        children: &[Node],
        controls: &mut BTreeMap<String, Handle>,
    ) -> Result<Vec<El>, String> {
        children
            .iter()
            .map(|node| self.node(node, controls))
            .collect()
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
                palette: &Palette::HEIKO,
                registry: &state.registry,
                mount,
                bindings: &bindings,
                on_press: Rc::new(move |state: &mut Test, handle| {
                    if let Some(target) =
                        state.registry.resolve(&owner(surface), handle)
                    {
                        state.received.push(target.clone());
                    }
                }),
                child: &|_| None,
                compact: cx.window_size().0 < 720.0,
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
            palette: &Palette::HEIKO,
            registry: &registry,
            mount,
            bindings: &bindings,
            on_press: Rc::new(|_: &mut (), _| {}),
            child: &|_| None,
            compact: false,
        }
        .render(&plan);
        assert!(
            matches!(result, Err(error) if error.contains("repeats a native control"))
        );
    }
}
