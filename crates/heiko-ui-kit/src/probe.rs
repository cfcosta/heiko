//! Lightweight prepaint UI probe for automated GPUI/Luau UI tests.
//!
//! When inactive (the default in production), [`attach`] is a single
//! `AtomicBool::load(Ordering::Relaxed)` no-op and allocates nothing. When
//! [`install`] is called by a test harness, interactive primitives record
//! their painted bounds and labels into the `UiProbe` GPUI global on each
//! frame so tests can address elements by id or text and check layout
//! invariants (zero-size controls, horizontal overflow).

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
