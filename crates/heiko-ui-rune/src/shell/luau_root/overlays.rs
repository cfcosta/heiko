use std::collections::BTreeSet;

use heiko_ui_client::{binding::LocalControl, plan::NodeKey};
use heiko_ui_client_luau::root::{
    Frame,
    MAX_OPEN_OVERLAYS,
    Overlay,
    OverlayKind,
};
use heiko_ui_kit_rune::theme::{Theme, radius, size, sp};
use heiko_ui_state::client_fields::FieldHandle;
use rune::{Align, El, ScrollSpec, Side, col, el};

#[derive(Clone, PartialEq, Eq)]
struct Open {
    id: NodeKey,
    anchor: LocalControl,
    kind: OverlayKind,
    restore_field: Option<FieldHandle>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Stack(Vec<Open>);

impl Stack {
    pub(super) fn reconcile(&mut self, frame: &Frame) {
        let mut active = &frame.base_controls;
        let active_count = self
            .0
            .iter()
            .take_while(|open| {
                let Some(overlay) = frame.overlays.get(&open.id) else {
                    return false;
                };
                if overlay.kind != open.kind
                    || !frame.can_open_from(&open.id, active, &open.anchor)
                {
                    return false;
                }
                active = &overlay.controls;
                true
            })
            .count();
        self.0.truncate(active_count);
    }

    pub(super) fn visible<'a>(
        &'a self,
        frame: &'a Frame,
    ) -> impl Iterator<Item = (&'a NodeKey, &'a Overlay, &'a LocalControl)>
    + Clone
    + 'a {
        self.0
            .iter()
            .map(|open| (&open.id, &frame.overlays[&open.id], &open.anchor))
    }

    pub(super) fn exposed<'a>(
        &self,
        frame: &'a Frame,
    ) -> &'a BTreeSet<LocalControl> {
        self.top()
            .map_or(&frame.base_controls, |id| &frame.overlays[id].controls)
    }

    pub(super) fn can_open_from(
        &self,
        frame: &Frame,
        id: &NodeKey,
        anchor: &LocalControl,
    ) -> bool {
        self.0.len() < MAX_OPEN_OVERLAYS
            && self.0.iter().all(|open| &open.id != id)
            && frame.can_open_from(id, self.exposed(frame), anchor)
    }

    pub(super) fn open(
        &mut self,
        id: NodeKey,
        overlay: &Overlay,
        anchor: LocalControl,
        restore_field: Option<FieldHandle>,
    ) {
        self.0.push(Open {
            id,
            anchor,
            kind: overlay.kind,
            restore_field,
        });
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.0.iter().any(|open| open.id.0 == id)
    }

    pub(super) fn top(&self) -> Option<&NodeKey> {
        self.0.last().map(|open| &open.id)
    }

    pub(super) fn pop(&mut self) -> Option<FieldHandle> {
        self.0.pop().and_then(|open| open.restore_field)
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

pub(super) fn surface(
    id: &NodeKey,
    overlay: &Overlay,
    anchor: &str,
    boundary: &str,
    content: El,
    theme: &Theme,
    viewport: (f32, f32),
) -> El {
    let (width, height) = viewport;
    let inset = sp(3.0);
    let scrolling = overlay.kind != OverlayKind::Drawer;
    let content = if scrolling {
        el().w_full()
            .min_h(0.)
            .scroll(ScrollSpec::default())
            .child(content)
    } else {
        content.w_full().h_full().min_h(0.)
    };
    let panel = col()
        .key(format!("client-overlay-{}", id.0))
        .min_w(0.0)
        .max_h((height - 2.0 * inset).max(0.0) * 0.8)
        .px(sp(3.0))
        .py(sp(3.0))
        .radius(radius::LARGE)
        .fill(theme.panel)
        .border(size::LINE, theme.border_strong)
        .role("dialog")
        .label(&overlay.label)
        .focus_return(anchor)
        .child(content);
    match overlay.kind {
        OverlayKind::Popover => panel
            .w((width - 2.0 * inset).clamp(0.0, sp(80.0)))
            .anchored_fit(anchor, Side::Bottom, Align::Start, sp(1.0))
            .anchored_in(boundary)
            .anchored_margin(inset),
        OverlayKind::Drawer => {
            if id.0 == super::native_slots::inspector::DRAWER {
                let drawer = (width * 0.88).clamp(260., 340.).min(width);
                panel.w(drawer).h_full().max_h(height).pin(
                    None,
                    Some(0.),
                    Some(0.),
                    Some(0.),
                )
            } else {
                let drawer = (width * 0.82).clamp(200., 280.).min(width);
                panel.w(drawer).h_full().max_h(height).pin(
                    Some(0.),
                    Some(0.),
                    None,
                    Some(0.),
                )
            }
        }
        OverlayKind::Sheet => {
            let left = ((width - sp(136.0)) * 0.5).max(inset);
            panel.pin(Some(left), None, Some(left), Some(inset))
        }
    }
}
