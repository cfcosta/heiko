//! Lightweight prepaint UI probe for automated GPUI/Luau UI tests.
//!
//! When inactive (the default in production), [`attach`] is a single
//! `AtomicBool::load(Ordering::Relaxed)` no-op and allocates nothing. When
//! [`install`] is called by a test harness, interactive primitives record
//! their painted bounds and labels into the `UiProbe` GPUI global on each
//! frame so tests can address elements by id or text and check layout
//! invariants (zero-size controls, horizontal overflow).
//!
//! A container that scrolls sideways is recorded too ([`scroller`]):
//! what is inside one may run past the screen's side, since the person
//! scrolls to it, while the container itself may not ([`runs_out`]).

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Bounds, Div, Global, Pixels};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// A single painted element captured during prepaint.
#[derive(Debug, Clone)]
pub struct ProbedElement {
    pub id: String,
    pub kind: &'static str,
    pub text: String,
    pub bounds: Bounds<Pixels>,
}

/// Per-`App` collection of elements painted in the most recent frame.
#[derive(Default)]
pub struct UiProbe {
    elements: Vec<ProbedElement>,
}

impl Global for UiProbe {}

/// Enables UI probing for this process and installs a fresh [`UiProbe`]
/// global on `cx`.
pub fn install(cx: &mut App) {
    ENABLED.store(true, Ordering::Relaxed);
    cx.set_global(UiProbe::default());
}

/// Clears captured elements at the start of a new frame render.
pub fn clear(cx: &mut App) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    if cx.has_global::<UiProbe>() {
        cx.global_mut::<UiProbe>().elements.clear();
    }
}

/// Returns a snapshot of all elements captured in the most recent frame.
pub fn snapshot(cx: &App) -> Vec<ProbedElement> {
    cx.try_global::<UiProbe>()
        .map(|probe| probe.elements.clone())
        .unwrap_or_default()
}

/// Records `element` directly into the active [`UiProbe`], if installed.
pub fn push(
    id: impl Into<String>,
    kind: &'static str,
    text: impl Into<String>,
    bounds: Bounds<Pixels>,
    cx: &mut App,
) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    if cx.has_global::<UiProbe>() {
        cx.global_mut::<UiProbe>().elements.push(ProbedElement {
            id: id.into(),
            kind,
            text: text.into(),
            bounds,
        });
    }
}

pub use heiko_ui_data::probe::SCROLLER;
use heiko_ui_data::probe::{ProbeRect, in_scroller_rect, runs_out_rect};

/// Wraps `scrolling`, an element that scrolls sideways, in a box of
/// its size that the probe records as a [`SCROLLER`]. The box is a
/// column that does not shrink and is as wide as where it sits.
pub fn scroller(
    scrolling: impl gpui::IntoElement,
    id: impl Into<String>,
) -> Div {
    use gpui::{ParentElement as _, Styled as _};
    attach(
        gpui::div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .min_w(crate::theme::size::NONE),
        id,
        SCROLLER,
        "",
    )
    .child(scrolling)
}

/// `bounds` as a toolkit-free rect, in px.
fn probe_rect(bounds: &Bounds<Pixels>) -> ProbeRect {
    ProbeRect {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
    }
}

fn kinds_and_rects(
    elements: &[ProbedElement],
) -> impl Iterator<Item = (&str, ProbeRect)> {
    elements.iter().map(|el| (el.kind, probe_rect(&el.bounds)))
}

/// Whether `el` is inside one of the sideways scrollers among
/// `elements`: between the top and the bottom of one. Where it is
/// along the row says nothing, since the row scrolls
/// ([`in_scroller_rect`]).
pub fn in_scroller(el: &ProbedElement, elements: &[ProbedElement]) -> bool {
    in_scroller_rect(el.kind, probe_rect(&el.bounds), kinds_and_rects(elements))
}

/// The layout law of the screen's sides: whether `el` runs out of a
/// screen `width` wide, by more than a pixel. What is inside a
/// sideways scroller does not, wherever it is; the scroller itself is
/// held to the law ([`runs_out_rect`]).
pub fn runs_out(
    el: &ProbedElement,
    elements: &[ProbedElement],
    width: f32,
) -> bool {
    runs_out_rect(
        el.kind,
        probe_rect(&el.bounds),
        kinds_and_rects(elements),
        width,
    )
}

/// Attaches a prepaint bounds probe to `el` when UI probing is enabled.
///
/// Unions the bounds of `el`'s children (which equals `el`'s painted box
/// without altering flex layout or positioning).
pub fn attach(
    el: Div,
    id: impl Into<String>,
    kind: &'static str,
    text: impl Into<String>,
) -> Div {
    if !ENABLED.load(Ordering::Relaxed) {
        return el;
    }
    let id = id.into();
    let text = text.into();
    el.on_children_prepainted(move |children, _window, cx| {
        let Some(first) = children.first().copied() else {
            return;
        };
        let bounds = children
            .into_iter()
            .skip(1)
            .fold(first, |acc, next| acc.union(&next));
        push(id.clone(), kind, text.clone(), bounds, cx);
    })
}
