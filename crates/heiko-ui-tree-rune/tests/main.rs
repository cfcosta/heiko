//! Integration tests for `heiko-ui-tree-rune` (`client::Draw`, `prose`, `style`).

mod live_rune_prose;
mod shared_rune_tokens;

use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    binding::{Owner, Registry},
    plan::{Limits, Node as ClientNode, Plan},
};
use heiko_ui_data::{
    probe::{ProbeRect, SCROLLER, runs_out_rect},
    theme::Palette,
};
use heiko_ui_tree_rune::client;
use rune::{Cx, El, Runtime, col};

pub(crate) struct Harness {
    pub(crate) node: ClientNode,
    pub(crate) width: f32,
}

impl Harness {
    pub(crate) fn new(node: ClientNode, width: f32) -> Self {
        Self { node, width }
    }
}

pub(crate) fn render_harness(state: &Harness, _cx: &mut Cx<Harness>) -> El {
    let plan = Plan::new(state.node.clone(), Limits::default()).unwrap();
    let mut registry = Registry::<()>::default();
    let mount = registry
        .mount(Owner {
            window: 1,
            surface: "test".to_owned(),
            package: PackageId::new("test"),
            contribution: ContributionId::new("page"),
            workspace: None,
        })
        .unwrap();
    let rendered = client::Draw {
        palette: &Palette::HEIKO,
        registry: &registry,
        mount,
        bindings: &BTreeMap::new(),
        on_press: Rc::new(|_: &mut Harness, _, _| {}),
        preserve_focus: None,
        child: &|_| None,
        is_open: None,
        on_virtual_range: None,
        virtual_scroll: None,
        compact: state.width < 600.0,
        width: state.width,
    }
    .render(&plan)
    .unwrap()
    .view;

    col().w(state.width).min_w(0.0).child(rendered)
}

pub(crate) fn assert_layout_within_bounds(rt: &Runtime<Harness>, width: f32) {
    let elements = rt.elements();
    let boxes: Vec<(&str, ProbeRect)> = elements
        .iter()
        .map(|el| {
            let kind = if el.scroll_axes[0] { SCROLLER } else { el.role };
            let rect = ProbeRect {
                x: el.rect[0],
                y: el.rect[1],
                width: el.rect[2],
                height: el.rect[3],
            };
            (kind, rect)
        })
        .collect();

    for (info, &(kind, rect)) in elements.iter().zip(&boxes) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            continue;
        }
        assert!(
            !runs_out_rect(kind, rect, boxes.iter().copied(), width),
            "element {:?} (role={}, key={:?}, text={:?}) ran out of width {width}: rect={rect:?}",
            info.path,
            info.role,
            info.key,
            info.text,
        );
    }
}
