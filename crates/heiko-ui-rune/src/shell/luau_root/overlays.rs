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
                if overlay.anchor != open.anchor
                    || overlay.kind != open.kind
                    || !frame.can_open(&open.id, active)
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
    ) -> impl Iterator<Item = (&'a NodeKey, &'a Overlay)> + Clone + 'a {
        self.0
            .iter()
            .map(|open| (&open.id, &frame.overlays[&open.id]))
    }

    pub(super) fn exposed<'a>(
        &self,
        frame: &'a Frame,
    ) -> &'a BTreeSet<LocalControl> {
        self.top()
            .map_or(&frame.base_controls, |id| &frame.overlays[id].controls)
    }

    pub(super) fn can_open(&self, frame: &Frame, id: &NodeKey) -> bool {
        self.0.len() < MAX_OPEN_OVERLAYS
            && self.0.iter().all(|open| &open.id != id)
            && frame.can_open(id, self.exposed(frame))
    }

    pub(super) fn open(
        &mut self,
        id: NodeKey,
        overlay: &Overlay,
        restore_field: Option<FieldHandle>,
    ) {
        self.0.push(Open {
            id,
            anchor: overlay.anchor.clone(),
            kind: overlay.kind,
            restore_field,
        });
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
        .child(
            el().w_full()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(content),
        );
    match overlay.kind {
        OverlayKind::Popover => panel
            .w((width - 2.0 * inset).clamp(0.0, sp(80.0)))
            .anchored_fit(anchor, Side::Bottom, Align::Start, sp(1.0))
            .anchored_in(boundary)
            .anchored_margin(inset),
        OverlayKind::Sheet => {
            let left = ((width - sp(136.0)) * 0.5).max(inset);
            panel.pin(Some(left), None, Some(left), Some(inset))
        }
    }
}
