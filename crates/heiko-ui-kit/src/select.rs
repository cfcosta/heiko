//! Text the person can select and copy, as in a browser: drag across it,
//! double-click a word, and copy with ctrl+c (cmd+c on a Mac).
//!
//! GPUI draws text that cannot be selected. A [`selection_scope`] makes
//! the [`Selectable`] texts drawn inside it one document ([`init`]
//! binds the copy): each frame
//! they register their layouts in the order they are drawn, a drag runs
//! from one text to another in that order, and the selection paints
//! behind the glyphs. Outside a scope a [`Selectable`] is plain text.
//!
//! A text is known across frames by its contents and how many texts
//! with the same contents were drawn before it, so callers name none.
//! A selection only covers what is drawn: one end scrolled out of a
//! list is taken as being before the texts drawn. Those rules, and the
//! words a double-click takes, are [`heiko_ui_data::selection`]'s; this
//! module adds where the texts are on the screen.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement,
    App,
    Bounds,
    ClipboardItem,
    CursorStyle,
    DispatchPhase,
    Element,
    ElementId,
    GlobalElementId,
    Hitbox,
    HitboxBehavior,
    Hsla,
    InspectorElementId,
    IntoElement,
    LayoutId,
    MouseButton,
    MouseDownEvent,
    MouseMoveEvent,
    MouseUpEvent,
    Pixels,
    Point,
    StyledText,
    TextLayout,
    Window,
    fill,
    point,
};
use heiko_ui_data::selection::{Document, Drawn, End};

/// What GPUI keeps of a text drawn this frame: its layout and where it
/// was drawn.
struct Laid {
    layout: TextLayout,
    bounds: Bounds<Pixels>,
}

/// What a scope knows: the texts drawn this frame, in order, and the
/// selection ([`Document`]).
#[derive(Default)]
pub struct State {
    document: Document<Laid>,
    /// The color the selection paints in.
    color: Option<Hsla>,
}

/// The scope whose texts are being drawn now, if any.
#[derive(Default)]
struct Current(Option<Rc<RefCell<State>>>);

impl gpui::Global for Current {}

fn current(cx: &App) -> Option<Rc<RefCell<State>>> {
    cx.try_global::<Current>()
        .and_then(|current| current.0.clone())
}

fn set_current(state: Option<Rc<RefCell<State>>>, cx: &mut App) {
    cx.set_global(Current(state));
}

impl State {
    /// The text under `position`, and the offset there.
    fn hit(&self, position: Point<Pixels>) -> Option<End> {
        let at = self
            .document
            .drawn()
            .iter()
            .position(|drawn| drawn.laid.bounds.contains(&position))?;
        Some(self.end_at(at, position))
    }

    /// The place nearest `position`, for a drag that leaves the texts:
    /// in a text level with it, the nearest across; above every text,
    /// the first's start; else the end of the lowest text above it.
    fn nearest(&self, position: Point<Pixels>) -> Option<End> {
        let drawn = self.document.drawn();
        let level = (0..drawn.len())
            .filter(|&at| {
                let bounds = drawn[at].laid.bounds;
                bounds.top() <= position.y && position.y <= bounds.bottom()
            })
            .min_by(|&a, &b| {
                distance_x(drawn[a].laid.bounds, position.x)
                    .total_cmp(&distance_x(drawn[b].laid.bounds, position.x))
            });
        if let Some(at) = level {
            return Some(self.end_at(at, position));
        }
        let above = (0..drawn.len())
            .filter(|&at| drawn[at].laid.bounds.bottom() < position.y)
            .max_by(|&a, &b| {
                f32::from(drawn[a].laid.bounds.bottom())
                    .total_cmp(&f32::from(drawn[b].laid.bounds.bottom()))
            });
        match above {
            Some(at) => Some(self.document.end_in(at, drawn[at].text.len())),
            None => (!drawn.is_empty()).then(|| self.document.end_in(0, 0)),
        }
    }

    /// The end in the `at`th drawn text nearest `position`.
    fn end_at(&self, at: usize, position: Point<Pixels>) -> End {
        let index = index_at(&self.document.drawn()[at], position);
        self.document.end_in(at, index)
    }
}

/// How far `x` is from `bounds` across: 0 within it.
fn distance_x(bounds: Bounds<Pixels>, x: Pixels) -> f32 {
    if x < bounds.left() {
        f32::from(bounds.left() - x)
    } else if x > bounds.right() {
        f32::from(x - bounds.right())
    } else {
        0.
    }
}

/// The byte offset in `drawn` nearest `position`, clamped into its
/// lines; [`Document::end_in`] moves it to a character boundary.
fn index_at(drawn: &Drawn<Laid>, position: Point<Pixels>) -> usize {
    let bounds = drawn.laid.bounds;
    let inside = point(
        position.x.clamp(bounds.left(), bounds.right()),
        position
            .y
            .clamp(bounds.top(), bounds.bottom() - gpui::px(1.)),
    );
    match drawn.laid.layout.index_for_position(inside) {
        Ok(index) | Err(index) => index,
    }
}

/// The rectangles covering bytes `range` of a laid out text.
fn rects(
    layout: &TextLayout,
    bounds: Bounds<Pixels>,
    range: std::ops::Range<usize>,
) -> Vec<Bounds<Pixels>> {
    let line = layout.line_height();
    let (Some(start), Some(end)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end),
    ) else {
        return Vec::new();
    };
    if start.y == end.y {
        return vec![Bounds::from_corners(start, point(end.x, end.y + line))];
    }
    let mut rects = vec![Bounds::from_corners(
        start,
        point(bounds.right(), start.y + line),
    )];
    if end.y > start.y + line {
        rects.push(Bounds::from_corners(
            point(bounds.left(), start.y + line),
            point(bounds.right(), end.y),
        ));
    }
    rects.push(Bounds::from_corners(
        point(bounds.left(), end.y),
        point(end.x, end.y + line),
    ));
    rects
}

/// Makes the [`Selectable`] texts in `child` one selectable document,
/// its selection painted in `color`.
pub fn selection_scope(
    id: impl Into<ElementId>,
    color: Hsla,
    child: impl IntoElement,
) -> SelectionScope {
    SelectionScope {
        id: id.into(),
        color,
        child: child.into_any_element(),
    }
}

/// See [`selection_scope`].
pub struct SelectionScope {
    id: ElementId,
    color: Hsla,
    child: AnyElement,
}

/// The scope's state across frames, kept as its element state.
#[derive(Default)]
struct Kept(Rc<RefCell<State>>);

impl IntoElement for SelectionScope {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SelectionScope {
    type RequestLayoutState = ();
    type PrepaintState = Rc<RefCell<State>>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(
        &self,
    ) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let state = window.with_element_state::<Kept, _>(
            id.expect("a scope has an id"),
            |kept, _| {
                let kept = kept.unwrap_or_default();
                (kept.0.clone(), kept)
            },
        );
        state.borrow_mut().document.begin_frame();
        let outer = current(cx);
        set_current(Some(state.clone()), cx);
        self.child.prepaint(window, cx);
        set_current(outer, cx);
        state
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let outer = current(cx);
        set_current(Some(state.clone()), cx);
        // The selection paints behind each text, as the text paints.
        state.borrow_mut().color = Some(self.color);
        self.child.paint(window, cx);
        set_current(outer, cx);

        let down = state.clone();
        window.on_mouse_event(
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                {
                    return;
                }
                let mut state = down.borrow_mut();
                let hit = bounds
                    .contains(&event.position)
                    .then(|| state.hit(event.position))
                    .flatten();
                let had = state.document.has_selection();
                match hit {
                    Some(end) if event.click_count >= 3 => {
                        state.document.pick_text(end);
                    }
                    Some(end) if event.click_count >= 2 => {
                        state.document.pick_word(end);
                    }
                    Some(end) => state.document.press(end),
                    None => state.document.clear(),
                }
                let has = state.document.has_selection();
                drop(state);
                mark(&down, has, cx);
                if had || has {
                    window.refresh();
                }
            },
        );
        let moved = state.clone();
        window.on_mouse_event(
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let mut state = moved.borrow_mut();
                if !state.document.is_dragging() {
                    return;
                }
                if event.pressed_button != Some(MouseButton::Left) {
                    state.document.lift();
                    return;
                }
                let before = state.document.ends();
                let nearest = state.nearest(event.position);
                state.document.drag(nearest);
                if state.document.ends() != before {
                    let has = state.document.has_selection();
                    drop(state);
                    mark(&moved, has, cx);
                    window.refresh();
                }
            },
        );
        let up = state.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
            {
                up.borrow_mut().document.lift();
            }
        });
    }
}

/// The scope whose selection ctrl+c copies: the last one the person
/// selected in, while it selects anything.
#[derive(Default)]
struct Selected(Option<std::rc::Weak<RefCell<State>>>);

impl gpui::Global for Selected {}

/// Marks `state` as the scope ctrl+c copies from when it `has` a
/// selection, or as copying nothing when it was that scope.
fn mark(state: &Rc<RefCell<State>>, has: bool, cx: &mut App) {
    let selected = cx.default_global::<Selected>();
    if has {
        selected.0 = Some(Rc::downgrade(state));
    } else if selected
        .0
        .as_ref()
        .is_some_and(|weak| weak.as_ptr() == Rc::as_ptr(state))
    {
        selected.0 = None;
    }
}

/// Copies the selection with ctrl+c (cmd+c on a Mac), wherever the
/// focus is: before any field's own copy, and only while text is
/// selected, so a field's copy works once a click left the text. Call
/// it once per app.
pub fn init(cx: &mut App) {
    cx.intercept_keystrokes(|event, _, cx| {
        let keystroke = &event.keystroke;
        let copy = keystroke.key == "c"
            && keystroke.modifiers.secondary()
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift;
        if !copy {
            return;
        }
        let state = cx
            .try_global::<Selected>()
            .and_then(|selected| selected.0.as_ref()?.upgrade());
        let Some(text) =
            state.and_then(|state| state.borrow().document.selected_text())
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.stop_propagation();
    })
    .detach();
}

/// `text`, selectable inside a [`selection_scope`].
pub fn selectable(text: StyledText) -> Selectable {
    let layout = text.layout().clone();
    Selectable {
        layout,
        child: text.into_any_element(),
        cursor: true,
    }
}

/// `child`, which draws the text `layout` lays out, selectable inside a
/// [`selection_scope`]: for a text wrapped in another element, such as
/// an `InteractiveText` with links, which keeps its own cursor.
pub fn selectable_with(
    layout: TextLayout,
    child: impl IntoElement,
) -> Selectable {
    Selectable {
        layout,
        child: child.into_any_element(),
        cursor: false,
    }
}

/// See [`selectable`].
pub struct Selectable {
    layout: TextLayout,
    child: AnyElement,
    /// Shows the text cursor over it.
    cursor: bool,
}

impl IntoElement for Selectable {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// What a [`Selectable`] keeps from prepaint to paint.
pub struct Placed {
    /// Its place among the scope's texts, inside a scope.
    at: Option<usize>,
    hitbox: Option<Hitbox>,
}

impl Element for Selectable {
    type RequestLayoutState = ();
    type PrepaintState = Placed;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(
        &self,
    ) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child.prepaint(window, cx);
        let Some(state) = current(cx) else {
            return Placed {
                at: None,
                hitbox: None,
            };
        };
        let at = state.borrow_mut().document.register(
            self.layout.text(),
            Laid {
                layout: self.layout.clone(),
                bounds,
            },
        );
        Placed {
            at: Some(at),
            hitbox: self
                .cursor
                .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal)),
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        placed: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let (Some(at), Some(state)) = (placed.at, current(cx)) {
            let (range, color) = {
                let state = state.borrow();
                (state.document.range_of(at), state.color)
            };
            if let (Some(range), Some(color)) = (range, color) {
                for rect in rects(&self.layout, bounds, range) {
                    window.paint_quad(fill(rect, color));
                }
            }
        }
        if let Some(hitbox) = &placed.hitbox {
            window.set_cursor_style(CursorStyle::IBeam, hitbox);
        }
        self.child.paint(window, cx);
    }
}
