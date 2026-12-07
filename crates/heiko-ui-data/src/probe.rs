//! The layout laws a UI probe checks, without a toolkit: where painted
//! boxes sit, and whether one runs out of the screen's sides.
//!
//! A renderer records each painted box as a [`ProbedBox`] (the renderer does so
//! in `heiko_ui_kit::probe`). A container that scrolls sideways is
//! recorded too, as a [`SCROLLER`]: what is inside one may run past the
//! screen's side, since the person scrolls to it, while the container
//! itself may not ([`runs_out_rect`]).

/// How far, in px, a box may stray past an edge and still count as
/// inside it: layout rounds to whole pixels.
const SLACK: f32 = 1.;

/// The kind of a container that scrolls sideways.
pub const SCROLLER: &str = "scroller";

/// A painted box's place and size, in px from the window's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl ProbeRect {
    pub fn top(&self) -> f32 {
        self.y
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn left(&self) -> f32 {
        self.x
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }
}

/// A single painted box captured during a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbedBox {
    pub id: String,
    pub kind: &'static str,
    pub text: String,
    pub rect: ProbeRect,
}

impl ProbedBox {
    /// Whether it sits inside one of the sideways scrollers among
    /// `boxes` ([`in_scroller_rect`]).
    pub fn in_scroller(&self, boxes: &[ProbedBox]) -> bool {
        in_scroller_rect(self.kind, self.rect, kinds_and_rects(boxes))
    }

    /// Whether it runs out of a screen `width` wide ([`runs_out_rect`]).
    pub fn runs_out(&self, boxes: &[ProbedBox], width: f32) -> bool {
        runs_out_rect(self.kind, self.rect, kinds_and_rects(boxes), width)
    }
}

fn kinds_and_rects(
    boxes: &[ProbedBox],
) -> impl Iterator<Item = (&str, ProbeRect)> {
    boxes.iter().map(|probed| (probed.kind, probed.rect))
}

/// Whether a box of `kind` at `rect` is inside one of the sideways
/// scrollers among `boxes` (each a kind and a rect): between the top
/// and the bottom of one, give or take a pixel. Where it is along the
/// row says nothing, since the row scrolls. A scroller is never inside
/// another: it is held to the law itself.
pub fn in_scroller_rect<'a>(
    kind: &str,
    rect: ProbeRect,
    boxes: impl IntoIterator<Item = (&'a str, ProbeRect)>,
) -> bool {
    kind != SCROLLER
        && boxes.into_iter().any(|(other, scroller)| {
            other == SCROLLER
                && rect.top() >= scroller.top() - SLACK
                && rect.bottom() <= scroller.bottom() + SLACK
        })
}

/// The layout law of the screen's sides: whether a box of `kind` at
/// `rect` runs out of a screen `width` wide, by more than a pixel. What
/// is inside a sideways scroller among `boxes` does not, wherever it is.
pub fn runs_out_rect<'a>(
    kind: &str,
    rect: ProbeRect,
    boxes: impl IntoIterator<Item = (&'a str, ProbeRect)>,
    width: f32,
) -> bool {
    (rect.left() < -SLACK || rect.right() > width + SLACK)
        && !in_scroller_rect(kind, rect, boxes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> ProbeRect {
        ProbeRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_pixel_past_the_side_is_still_inside() {
        let none: [(&str, ProbeRect); 0] = [];
        assert!(!runs_out_rect(
            "button",
            rect(-1., 0., 391., 10.),
            none,
            390.
        ));
        assert!(runs_out_rect(
            "button",
            rect(-1.5, 0., 10., 10.),
            none,
            390.
        ));
        assert!(runs_out_rect(
            "button",
            rect(0., 0., 391.5, 10.),
            none,
            390.
        ));
    }

    #[test]
    fn what_a_scroller_holds_may_run_out_but_not_the_scroller() {
        let scroller = rect(0., 100., 390., 40.);
        let inside = rect(300., 101., 400., 38.);
        let below = rect(300., 150., 400., 38.);
        let boxes = [(SCROLLER, scroller), ("cell", inside), ("cell", below)];
        assert!(!runs_out_rect("cell", inside, boxes, 390.));
        assert!(runs_out_rect("cell", below, boxes, 390.));
        let wide = rect(0., 100., 500., 40.);
        assert!(runs_out_rect(SCROLLER, wide, [(SCROLLER, wide)], 390.));
    }
}
