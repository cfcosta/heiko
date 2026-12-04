//! The views of plugins' tree widgets (ADR 0045), kept by the window
//! from one draw to the next.
//!
//! - A terminal: the tree carries what was written; the window keeps a
//!   [`TerminalView`] per terminal, for its scrollback and selection,
//!   fed what the tree gained since it last drew, and frozen once the
//!   program ends.
//! - A ticker: the tree carries when it started and stopped, or when it
//!   is due; the window draws what it reads now, and keeps a timer that
//!   draws it again each second while it still changes and is shown.
//! - A picture or a fetched tree: asked of the plugin's host half the
//!   first time it is drawn, and kept by its key.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{
    AnyElement,
    App,
    AppContext as _,
    Entity,
    IntoElement,
    ParentElement as _,
    rems,
};
use heiko_terminal::Size;
use heiko_ui_kit::{
    components::mono,
    terminal::{TerminalView, ViewOptions},
    theme::{MONO, Theme, Type, theme},
    ticker::now,
};
use heiko_ui_tree::{TerminalSpec, TickerSpec, WidgetSpec};

use crate::plugins::Asker;

/// Maximum cached entries per widget map in a single window.
const MAX_SCREENS: usize = 64;
const MAX_PICTURES: usize = 128;
const MAX_TREES: usize = 128;
const MAX_AREAS: usize = 128;

/// Bounded string-keyed map with least-recently-used eviction.
pub(crate) struct LruMap<V> {
    entries: HashMap<String, (V, u64)>,
    tick: u64,
    cap: usize,
}

impl<V> LruMap<V> {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
            cap,
        }
    }

    fn touch(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.entries.iter().map(|(key, (value, _))| (key, value))
    }

    pub(crate) fn get(&self, key: &str) -> Option<&V> {
        self.entries.get(key).map(|(value, _)| value)
    }

    pub(crate) fn get_mut_untouched(&mut self, key: &str) -> Option<&mut V> {
        self.entries.get_mut(key).map(|(value, _)| value)
    }

    pub(crate) fn get_touch(&mut self, key: &str) -> Option<&mut V> {
        let now = self.touch();
        self.entries.get_mut(key).map(|(value, used)| {
            *used = now;
            value
        })
    }

    pub(crate) fn get_or_insert_with(
        &mut self,
        key: String,
        make: impl FnOnce() -> V,
    ) -> &mut V {
        if !self.entries.contains_key(&key) {
            self.evict_for_insert();
        }
        let now = self.touch();
        let (value, used) =
            self.entries.entry(key).or_insert_with(|| (make(), now));
        *used = now;
        value
    }

    pub(crate) fn insert(&mut self, key: String, value: V) {
        if !self.entries.contains_key(&key) {
            self.evict_for_insert();
        }
        let now = self.touch();
        self.entries.insert(key, (value, now));
    }

    fn evict_for_insert(&mut self) {
        while self.entries.len() >= self.cap {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    #[cfg(test)]
    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.values().map(|(value, _)| value)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// One terminal's screen, and what it was fed.
struct Screen {
    view: Entity<TerminalView>,
    fed: Vec<u8>,
    size: (u16, u16),
}

/// Every tree widget's view in one window, by plugin and key.
pub struct TreeWidgets {
    screens: LruMap<Screen>,
    tickers: HashMap<String, Ticking>,
    pictures: LruMap<Fetched<std::sync::Arc<gpui::Image>, String>>,
    /// Each fetched tree: when it was asked for, until its answer comes.
    trees: LruMap<Fetched<std::sync::Arc<heiko_ui_plugin::tree::Node>>>,
    /// Each area that takes the keys: its focus, and the focus number it
    /// last took them for.
    areas: LruMap<(gpui::FocusHandle, Option<u64>)>,
    /// The areas drawn in the frame being built.
    drawn: std::collections::HashSet<String>,
    /// The areas the last frame drew: one drawn again after a frame
    /// without it (its screen came back) takes the keys again.
    last_drawn: std::collections::HashSet<String>,
    /// While the composer's place is drawn after holding the composer: an
    /// area drawn there takes the keys, whatever its focus number.
    pub(crate) composer_anew: bool,
}

impl Default for TreeWidgets {
    fn default() -> Self {
        Self {
            screens: LruMap::new(MAX_SCREENS),
            tickers: HashMap::new(),
            pictures: LruMap::new(MAX_PICTURES),
            trees: LruMap::new(MAX_TREES),
            areas: LruMap::new(MAX_AREAS),
            drawn: std::collections::HashSet::new(),
            last_drawn: std::collections::HashSet::new(),
            composer_anew: false,
        }
    }
}

impl TreeWidgets {
    /// Whether the keys are in an area the last frame did not draw (its
    /// screen left, or its plugin drew it no more), where nothing takes
    /// them and no binding of the window reaches: the next frame begins.
    pub(crate) fn stranded(&mut self, window: &gpui::Window, cx: &App) -> bool {
        let drawn = std::mem::take(&mut self.drawn);
        let stranded = self.areas.iter().any(|(id, (focus, _))| {
            !drawn.contains(id) && focus.contains_focused(window, cx)
        });
        self.last_drawn = drawn;
        stranded
    }

    /// Whether the keys are in one of the areas.
    pub(crate) fn holds_keys(&self, window: &gpui::Window, cx: &App) -> bool {
        self.areas.iter().any(|(_, (focus, _))| {
            focus.is_focused(window) || focus.contains_focused(window, cx)
        })
    }

    /// Whether the keys are in an area the frame just drawn left out:
    /// its plugin drew it no more, as an ask once answered.
    pub(crate) fn left_out(&self, window: &gpui::Window, cx: &App) -> bool {
        // Once drawn without it, the area holds the keys yet is in no
        // tree the window dispatches to: only its own handle says so.
        self.areas.iter().any(|(id, (focus, _))| {
            !self.drawn.contains(id) && focus.is_focused(window)
        })
    }
}

/// A host-fetched asset (image or tree), as far as the window has it.
#[derive(Clone)]
enum Fetched<T, M = ()> {
    /// Asked for at an instant, carrying optional decode metadata `M`.
    Waiting(M, std::time::Instant),
    Ready(T),
    Failed(String),
}

/// How long an image asked for waits before it is asked for again.
const RETRY: std::time::Duration = std::time::Duration::from_secs(10);

/// Reads `id` from `cache`, touching LRU only for settled entries, or marks it
/// `Waiting(meta, now)` and asks the host when missing or past [`RETRY`].
fn fetch_cached<T: Clone, M: Clone>(
    cache: &mut LruMap<Fetched<T, M>>,
    id: String,
    meta: M,
) -> (Fetched<T, M>, bool) {
    let entry = cache.get(&id).cloned();
    match entry {
        Some(settled @ (Fetched::Ready(_) | Fetched::Failed(_))) => {
            cache.get_touch(&id);
            (settled, false)
        }
        Some(waiting @ Fetched::Waiting(_, at)) if at.elapsed() < RETRY => {
            (waiting, false)
        }
        _ => {
            let waiting = Fetched::Waiting(meta, std::time::Instant::now());
            cache.insert(id, waiting.clone());
            (waiting, true)
        }
    }
}

impl TreeWidgets {
    /// Keeps what `plugin`'s host half answered for its picture `key`,
    /// `{ "data": base64 }`, or for its fetched tree `key`,
    /// `{ "tree": node }`; or `{ "error": why }`. An answer nothing waits
    /// for is dropped.
    pub fn fetched(
        &mut self,
        plugin: &str,
        key: &str,
        reply: &serde_json::Value,
    ) {
        use base64::Engine as _;

        let id = format!("{plugin}\u{0}{key}");
        if let Some(Fetched::Waiting(..)) = self.trees.get(&id) {
            let fetched = match reply.get("error").and_then(|e| e.as_str()) {
                Some(why) => Fetched::Failed(why.to_owned()),
                None => Fetched::Ready(std::sync::Arc::new(
                    heiko_ui_plugin::tree::Node::read(&reply["tree"]),
                )),
            };
            self.trees.insert(id, fetched);
            return;
        }
        let Some(Fetched::Waiting(mime, _)) = self.pictures.get(&id).cloned()
        else {
            return;
        };
        let data = reply.get("data").and_then(serde_json::Value::as_str);
        let picture = match (data, crate::attach::format_of(&mime)) {
            (Some(data), Some(format)) => {
                match base64::engine::general_purpose::STANDARD.decode(data) {
                    Ok(bytes) => Fetched::Ready(std::sync::Arc::new(
                        gpui::Image::from_bytes(format, bytes),
                    )),
                    Err(error) => Fetched::Failed(error.to_string()),
                }
            }
            (Some(_), None) => Fetched::Failed(format!("cannot draw {mime}")),
            (None, _) => Fetched::Failed(
                reply
                    .get("error")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("nothing came")
                    .to_owned(),
            ),
        };
        self.pictures.insert(id, picture);
    }
}

impl TreeWidgets {
    /// The fetched tree `key` of `plugin`, when its answer came: read
    /// without asking for it, so what draws a page can put the head of
    /// a fetched page in the page's bar.
    pub fn ready_tree(
        &self,
        plugin: &str,
        key: &str,
    ) -> Option<std::sync::Arc<heiko_ui_plugin::tree::Node>> {
        match self.trees.get(&format!("{plugin}\u{0}{key}"))? {
            Fetched::Ready(tree) => Some(tree.clone()),
            _ => None,
        }
    }
}

/// The fetched tree `key` of `handle`'s plugin, as the window has it:
/// asked of the host with `fetch` the first time, and again while no
/// answer came for a while.
pub fn tree(
    widgets: &Rc<RefCell<TreeWidgets>>,
    handle: &Asker,
    key: &str,
    fetch: &serde_json::Value,
    cx: &mut App,
) -> Option<Result<std::sync::Arc<heiko_ui_plugin::tree::Node>, String>> {
    let id = format!("{}\u{0}{key}", handle.plugin());
    let (state, ask) = fetch_cached(&mut widgets.borrow_mut().trees, id, ());
    if ask {
        handle.fetch(key.to_owned(), fetch.clone(), cx);
    }
    match state {
        Fetched::Ready(tree) => Some(Ok(tree)),
        Fetched::Failed(why) => Some(Err(why)),
        Fetched::Waiting(..) => None,
    }
}

/// The area of `spec` for `handle`'s plugin: its keys go to the plugin
/// while it has them, its fields let `through` keys come to it, a click
/// outside its fields gives it the keys, and so does a new focus number.
fn area(
    widgets: &Rc<RefCell<TreeWidgets>>,
    handle: &Asker,
    spec: heiko_ui_tree::KeysSpec,
    cx: &mut App,
) -> AnyElement {
    use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};

    let id = format!("{}\u{0}{}", handle.plugin(), spec.key);
    let (focus, refocus) = {
        let mut all = widgets.borrow_mut();
        let anew = all.composer_anew || !all.last_drawn.contains(&id);
        all.drawn.insert(id.clone());
        let (focus, last) = all
            .areas
            .get_or_insert_with(id, || (cx.focus_handle(), None));
        let refocus =
            spec.focus.is_some() && (spec.focus != *last || anew);
        *last = spec.focus;
        (focus.clone(), refocus)
    };
    if refocus {
        handle.focus(&focus, cx);
    }
    let (keys, through, on_key) = (spec.keys, spec.through, spec.on_key);
    let (pressed, clicked) = (focus.clone(), focus.clone());
    gpui::div()
        .track_focus(&focus)
        .flex()
        .flex_col()
        .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
            let Some(on_key) = &on_key else {
                return;
            };
            let stroke = &event.keystroke;
            let held = stroke.modifiers.control
                || stroke.modifiers.alt
                || stroke.modifiers.platform
                || stroke.modifiers.function;
            let key = stroke.key.as_str();
            if held {
                return;
            }
            if pressed.is_focused(window) {
                if keys.iter().any(|k| k == key) {
                    cx.stop_propagation();
                    on_key(key, false, cx);
                }
            } else if pressed.contains_focused(window, cx)
                && through.iter().any(|k| k == key)
            {
                cx.stop_propagation();
                on_key(key, true, cx);
            }
        })
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            // A field's own click keeps the keys; anywhere else in the
            // area takes them.
            let in_field = clicked.contains_focused(window, cx)
                && !clicked.is_focused(window);
            if !in_field {
                window.focus(&clicked, cx);
            }
        })
        .children(spec.children)
        .into_any_element()
}

/// The picture of `spec` for `handle`'s plugin, drawn: asked of the host
/// the first time, and again while no answer came for a while.
fn picture(
    widgets: &Rc<RefCell<TreeWidgets>>,
    handle: &Asker,
    spec: heiko_ui_plugin::tree::ImageSpec,
    cx: &mut App,
) -> AnyElement {
    use gpui::{Styled as _, StyledImage as _, prelude::FluentBuilder as _};
    use heiko_ui_kit::theme::{Design as _, sp};

    let id = format!("{}\u{0}{}", handle.plugin(), spec.key);
    let (picture, ask) =
        fetch_cached(&mut widgets.borrow_mut().pictures, id, spec.mime);
    if ask {
        handle.fetch(spec.key, spec.fetch, cx);
    }
    let t = theme(cx).clone();
    let frame = gpui::div()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .when_some(spec.height, |frame, height| {
            frame.h(rems(height.clamp(2., 80.)))
        });
    match picture {
        Fetched::Ready(image) => frame
            .child(
                gpui::img(image)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element(),
        Fetched::Waiting(..) => frame
            .min_h(rems(4.))
            .bg(t.card)
            .child(mono("Loading the image…", Type::CAPTION, t.dim))
            .into_any_element(),
        Fetched::Failed(error) => frame
            .min_h(rems(4.))
            .bg(t.card)
            .p(sp(3.))
            .child(
                gpui::div()
                    .typeset(Type::CAPTION)
                    .text_color(t.muted)
                    .child(format!("The image could not be loaded: {error}")),
            )
            .into_any_element(),
    }
}

/// A ticker's timer, and when the ticker was last drawn: the timer stops
/// once it has not been for a while.
struct Ticking {
    drawn: Rc<std::cell::Cell<std::time::Instant>>,
    _timer: gpui::Task<()>,
}

/// How long a ticker that is no longer drawn keeps its timer.
const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(2);

/// `spec`'s widget for `plugin`, drawn; `handle` draws the window again.
pub fn widget(
    widgets: &Rc<RefCell<TreeWidgets>>,
    handle: &Asker,
    spec: WidgetSpec,
    cx: &mut App,
) -> AnyElement {
    match spec {
        WidgetSpec::Terminal(spec) => {
            screen(widgets, handle.plugin(), spec, cx)
        }
        WidgetSpec::Ticker(spec) => {
            let text = tick(widgets, handle, spec, cx);
            mono(text, Type::CAPTION, theme(cx).text_soft).into_any_element()
        }
        WidgetSpec::Image(spec) => picture(widgets, handle, spec, cx),
        WidgetSpec::Keys(spec) => area(widgets, handle, spec, cx),
    }
}

/// What the ticker of `spec` reads now, with a timer drawing the window
/// again each second while it still changes; none once it stops.
fn tick(
    widgets: &Rc<RefCell<TreeWidgets>>,
    handle: &Asker,
    spec: TickerSpec,
    cx: &mut App,
) -> String {
    let id = format!("{}\u{0}{}", handle.plugin(), spec.key);
    let (text, changes) = spec.count.read(now());
    let mut all = widgets.borrow_mut();
    if !changes {
        all.tickers.remove(&id);
        return text;
    }
    if let Some(ticking) = all.tickers.get(&id) {
        ticking.drawn.set(std::time::Instant::now());
        return text;
    }
    let drawn = Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    all.tickers
        .retain(|_, ticking| ticking.drawn.get().elapsed() <= SHOWN_FOR);
    let (shown, handle, weak_widgets, tick_id) = (
        drawn.clone(),
        handle.clone(),
        Rc::downgrade(widgets),
        id.clone(),
    );
    let timer = cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            if shown.get().elapsed() > SHOWN_FOR {
                if let Some(widgets) = weak_widgets.upgrade() {
                    widgets.borrow_mut().tickers.remove(&tick_id);
                }
                return;
            }
            cx.update(|cx| handle.refresh(cx));
        }
    });
    all.tickers.insert(
        id,
        Ticking {
            drawn,
            _timer: timer,
        },
    );
    text
}

fn options(cols: u16, rows: u16, shown: Option<u16>, t: &Theme) -> ViewOptions {
    ViewOptions {
        size: Size { cols, rows },
        font_family: MONO.into(),
        font_size: rems(t.term.text.size / 16.),
        line_height: t.term.leading,
        palette: t.term.palette,
        visible_rows: shown.map(usize::from),
        ..ViewOptions::default()
    }
}

/// A screen showing `bytes` on a terminal of `options`' size: live, to
/// be fed more, or frozen.
fn made(
    bytes: &[u8],
    live: bool,
    options: ViewOptions,
    cx: &mut App,
) -> Option<Entity<TerminalView>> {
    let mut failed = false;
    let view = cx.new(|cx| {
        let view = if live {
            TerminalView::new(options.clone(), cx).and_then(|mut view| {
                view.write(bytes, cx)?;
                Ok(view)
            })
        } else {
            TerminalView::replay(bytes, options.clone(), cx)
        };
        view.unwrap_or_else(|_| {
            failed = true;
            TerminalView::frozen(Vec::new(), options.size.cols, options, cx)
        })
    });
    (!failed).then_some(view)
}

/// The screen of `spec`'s terminal for `plugin`, drawn: made the first
/// time, then fed what was written since, or made again from the start
/// when what was written is not what it was fed and more.
fn screen(
    terminals: &Rc<RefCell<TreeWidgets>>,
    plugin: &str,
    spec: TerminalSpec,
    cx: &mut App,
) -> AnyElement {
    match view(terminals, plugin, spec, cx) {
        Some(view) => view.into_any_element(),
        None => gpui::div()
            .child("This terminal could not be drawn.")
            .into_any_element(),
    }
}

/// [`screen`]'s view, or none when no terminal could be made.
fn view(
    terminals: &Rc<RefCell<TreeWidgets>>,
    plugin: &str,
    spec: TerminalSpec,
    cx: &mut App,
) -> Option<Entity<TerminalView>> {
    let id = format!("{plugin}\u{0}{}", spec.key);
    let size = (spec.cols, spec.rows);
    let kept = {
        let mut all = terminals.borrow_mut();
        all.screens.get_touch(&id).and_then(|screen| {
            if screen.size == size && spec.bytes.starts_with(&screen.fed) {
                Some((screen.view.clone(), screen.fed.len()))
            } else {
                None
            }
        })
    };
    let view = match kept {
        Some((view, fed_len)) => {
            let more = &spec.bytes[fed_len..];
            let fed_all = view.update(cx, |view, cx| {
                if view.is_frozen() {
                    return more.is_empty();
                }
                if !more.is_empty() && view.write(more, cx).is_err() {
                    return false;
                }
                if !spec.live {
                    let _ = view.freeze(cx);
                }
                true
            });
            if fed_all {
                if !more.is_empty() {
                    let mut all = terminals.borrow_mut();
                    if let Some(screen) = all.screens.get_mut_untouched(&id) {
                        screen.fed.extend_from_slice(more);
                    }
                }
                Some(view)
            } else {
                None
            }
        }
        None => None,
    };
    let view = match view {
        Some(view) => view,
        None => {
            let t = theme(cx).clone();
            let view = made(
                &spec.bytes,
                spec.live,
                options(spec.cols, spec.rows, spec.shown, &t),
                cx,
            )?;
            terminals.borrow_mut().screens.insert(
                id,
                Screen {
                    view: view.clone(),
                    fed: spec.bytes,
                    size,
                },
            );
            view
        }
    };
    Some(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::Ask;

    fn spec(bytes: &str, live: bool) -> TerminalSpec {
        TerminalSpec {
            key: "out.terminal".into(),
            bytes: bytes.as_bytes().to_vec(),
            cols: 20,
            rows: 4,
            live,
            shown: None,
        }
    }

    /// A ticker that still changes keeps one timer for its key, and one
    /// that stopped keeps none; each reads what its count says.
    #[gpui::test]
    fn a_ticker_keeps_a_timer_while_it_changes(cx: &mut gpui::TestAppContext) {
        use heiko_ui_kit::ticker::Count;

        let widgets = Rc::new(RefCell::new(TreeWidgets::default()));
        let handle = Asker::new("p", Rc::new(|_, _, _: &mut App| {}));
        let spec = |count| TickerSpec {
            key: "load.ticker".into(),
            count,
        };
        let going = Count::Since {
            since: now() - 83_000,
            until: None,
        };
        let read = cx.update(|cx| tick(&widgets, &handle, spec(going), cx));
        assert_eq!(read, "1:23");
        cx.update(|cx| tick(&widgets, &handle, spec(going), cx));
        assert_eq!(widgets.borrow().tickers.len(), 1);
        let stopped = Count::Since {
            since: 1_000,
            until: Some(84_999),
        };
        let read = cx.update(|cx| tick(&widgets, &handle, spec(stopped), cx));
        assert_eq!(read, "1:23");
        assert!(widgets.borrow().tickers.is_empty());
    }

    /// A fetched tree is asked of the host once, however often it draws,
    /// and drawn from its answer once that comes; an answer for another
    /// key is dropped.
    #[gpui::test]
    fn a_fetched_tree_is_asked_for_once(cx: &mut gpui::TestAppContext) {
        use heiko_ui_plugin::Request;
        use serde_json::json;

        let widgets = Rc::new(RefCell::new(TreeWidgets::default()));
        let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
        let sink = asked.clone();
        let handle = Asker::new(
            "p",
            Rc::new(move |_, ask, _: &mut App| {
                if let Ask::Plugin(request) = ask {
                    sink.borrow_mut().push(request)
                }
            }),
        );
        let fetch = json!({ "draw": "page" });
        let drawn = |cx: &mut gpui::TestAppContext| -> Option<
            Result<std::sync::Arc<heiko_ui_plugin::tree::Node>, String>,
        > {
            cx.update(|cx| tree(&widgets, &handle, "page/1", &fetch, cx))
        };
        assert_eq!(drawn(cx), None);
        assert_eq!(drawn(cx), None);
        assert_eq!(
            *asked.borrow(),
            [Request::Fetch {
                key: "page/1".into(),
                action: fetch.clone(),
            }]
        );
        let answer = json!({ "tree": { "piece": "text", "text": "hi" } });
        let expected = std::sync::Arc::new(heiko_ui_plugin::tree::Node::read(
            &answer["tree"],
        ));
        widgets.borrow_mut().fetched("p", "page/2", &answer);
        assert_eq!(drawn(cx), None);
        widgets.borrow_mut().fetched("p", "page/1", &answer);
        assert_eq!(drawn(cx), Some(Ok(expected)));
        widgets.borrow_mut().fetched(
            "p",
            "page/1",
            &json!({ "error": "late" }),
        );
        assert_eq!(asked.borrow().len(), 1, "a kept tree is not asked again");
    }

    /// A terminal is fed what it gained while it runs, frozen when it
    /// ends, and made again when what was written is not what it was fed
    /// and more.
    #[gpui::test]
    fn a_terminal_follows_what_was_written(cx: &mut gpui::TestAppContext) {
        cx.update(heiko_ui_kit::init);
        let terminals = Rc::new(RefCell::new(TreeWidgets::default()));
        let kept = || {
            terminals
                .borrow()
                .screens
                .values()
                .next()
                .unwrap()
                .view
                .clone()
        };
        cx.update(|cx| drop(view(&terminals, "p", spec("one\r\n", true), cx)));
        let first = kept();
        cx.update(|cx| {
            drop(view(&terminals, "p", spec("one\r\ntwo\r\n", true), cx))
        });
        assert_eq!(kept(), first, "fed, not made again");
        assert!(!first.read_with(cx, |view, _| view.is_frozen()));
        cx.update(|cx| {
            drop(view(&terminals, "p", spec("one\r\ntwo\r\n", false), cx))
        });
        assert!(first.read_with(cx, |view, _| view.is_frozen()));
        cx.update(|cx| {
            drop(view(&terminals, "p", spec("other\r\n", false), cx))
        });
        assert_ne!(kept(), first, "made again");
        assert_eq!(terminals.borrow().screens.len(), 1);
        // The window that kept them closes.
        drop(first);
        terminals.borrow_mut().screens.clear();
        cx.run_until_parked();
    }
}
