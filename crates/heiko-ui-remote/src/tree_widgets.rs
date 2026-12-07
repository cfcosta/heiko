//! The views of plugins' tree widgets (ADR 0045), kept by the window
//! from one draw to the next.
//!
//! - A terminal: the tree carries what was written; the window keeps a
//!   [`TerminalView`] per terminal, for its scrollback and selection,
//!   fed what the tree gained since it last drew ([`TerminalFeedState`]),
//!   and frozen once the program ends.
//! - A ticker: the tree carries when it started and stopped, or when it
//!   is due; the window draws what it reads now, and keeps a timer that
//!   draws it again each second while it still changes and is shown.
//! - A picture or a fetched tree: asked of the plugin's host half the
//!   first time it is drawn ([`FetchStateMachine`]), and kept by its key.
//! - A focusable keys area: tracked across frames ([`AreaFocusTracker`])
//!   so returning screens, new focus epochs, and replaced composers take
//!   focus cleanly and stranded focus returns to the window.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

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
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use crate::plugins::Asker;

/// Maximum cached entries per widget map in a single window.
const MAX_SCREENS: usize = 64;
const MAX_PICTURES: usize = 128;
const MAX_TREES: usize = 128;
const MAX_AREAS: usize = 128;

/// How long a fetched image or tree waits before it is asked for again.
pub const RETRY: Duration = Duration::from_secs(10);

/// Bounded string-keyed map with least-recently-used eviction.
///
/// Capacity is clamped to at least `1` so insertion always yields a valid
/// slot reference.
#[derive(Debug, Clone)]
pub struct LruMap<V> {
    entries: HashMap<String, (V, u64)>,
    tick: u64,
    cap: usize,
}

impl<V> LruMap<V> {
    pub fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
            cap: cap.max(1),
        }
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    fn touch(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.entries.iter().map(|(key, (value, _))| (key, value))
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.values().map(|(value, _)| value)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.entries.get(key).map(|(value, _)| value)
    }

    pub fn get_mut_untouched(&mut self, key: &str) -> Option<&mut V> {
        self.entries.get_mut(key).map(|(value, _)| value)
    }

    pub fn get_touch(&mut self, key: &str) -> Option<&mut V> {
        let now = self.touch();
        self.entries.get_mut(key).map(|(value, used)| {
            *used = now;
            value
        })
    }

    pub fn get_or_insert_with(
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

    pub fn insert(&mut self, key: String, value: V) {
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
}

/// Borrowed snapshot of a [`FetchStateMachine`]'s current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchView<'a, T, M = ()> {
    /// Never requested yet.
    Idle,
    /// Requested at `requested_at` with decode/request metadata `meta`.
    Loading { meta: &'a M, requested_at: Instant },
    /// Settled with `T`.
    Ready(&'a T),
    /// Settled with an error description.
    Failed(&'a str),
}

#[derive(Debug, Clone, Copy)]
enum FetchInput {
    /// Drawn/polled at `now`: start loading from `Idle`, or retry if
    /// `Loading` has waited at least `retry`.
    Poll { now: Instant, retry: Duration },
    /// An async reply arrived for an in-flight `Loading` request.
    Resolve,
    /// Unconditionally settle into `Ready` or `Failed` (local/disk seed or
    /// broadcast update).
    Store,
}

struct FetchContext<T, M> {
    meta: Option<M>,
    payload: Option<Result<T, String>>,
    should_request: bool,
    accepted: bool,
}

impl<T, M> Default for FetchContext<T, M> {
    fn default() -> Self {
        Self {
            meta: None,
            payload: None,
            should_request: false,
            accepted: false,
        }
    }
}

#[derive(Debug, Clone)]
struct FetchCore<T, M> {
    meta: Option<M>,
    value: Option<T>,
}

impl<T, M> Default for FetchCore<T, M> {
    fn default() -> Self {
        Self {
            meta: None,
            value: None,
        }
    }
}

impl<T, M> FetchCore<T, M> {
    fn apply_payload(
        &mut self,
        payload: Option<Result<T, String>>,
    ) -> Outcome<FetchState> {
        match payload {
            Some(Ok(value)) => {
                self.meta = None;
                self.value = Some(value);
                Transition(FetchState::ready())
            }
            Some(Err(error)) => {
                self.meta = None;
                self.value = None;
                Transition(FetchState::failed(error))
            }
            None => Handled,
        }
    }
}

#[state_machine(
    initial = "FetchState::idle()",
    state(name = "FetchState", derive(Debug, Clone, PartialEq, Eq)),
    superstate(name = "FetchSuperstate")
)]
impl<T: 'static, M: 'static> FetchCore<T, M> {
    #[state]
    fn idle(
        &mut self,
        context: &mut FetchContext<T, M>,
        event: &FetchInput,
    ) -> Outcome<FetchState> {
        match *event {
            FetchInput::Poll { now, .. } => {
                self.meta = context.meta.take();
                self.value = None;
                context.should_request = true;
                Transition(FetchState::loading(now))
            }
            FetchInput::Resolve => {
                context.payload = None;
                Handled
            }
            FetchInput::Store => {
                context.accepted = true;
                self.apply_payload(context.payload.take())
            }
        }
    }

    #[state]
    fn loading(
        &mut self,
        requested_at: &mut Instant,
        context: &mut FetchContext<T, M>,
        event: &FetchInput,
    ) -> Outcome<FetchState> {
        match *event {
            FetchInput::Poll { now, retry } => {
                if now.saturating_duration_since(*requested_at) >= retry {
                    self.meta = context.meta.take();
                    *requested_at = now;
                    context.should_request = true;
                }
                Handled
            }
            FetchInput::Resolve | FetchInput::Store => {
                context.accepted = true;
                self.apply_payload(context.payload.take())
            }
        }
    }

    #[state]
    fn ready(
        &mut self,
        context: &mut FetchContext<T, M>,
        event: &FetchInput,
    ) -> Outcome<FetchState> {
        match *event {
            FetchInput::Poll { .. } => Handled,
            FetchInput::Resolve => {
                context.payload = None;
                Handled
            }
            FetchInput::Store => {
                context.accepted = true;
                self.apply_payload(context.payload.take())
            }
        }
    }

    #[state]
    #[allow(clippy::ptr_arg)]
    fn failed(
        &mut self,
        error: &mut String,
        context: &mut FetchContext<T, M>,
        event: &FetchInput,
    ) -> Outcome<FetchState> {
        let _ = error;
        match *event {
            FetchInput::Poll { .. } => Handled,
            FetchInput::Resolve => {
                context.payload = None;
                Handled
            }
            FetchInput::Store => {
                context.accepted = true;
                self.apply_payload(context.payload.take())
            }
        }
    }
}

/// Sans-IO `statig` state machine (`Idle` -> `Loading` -> `Ready` / `Failed`)
/// governing async host fetches for plugin pictures, fetched trees, and
/// transcript images.
pub struct FetchStateMachine<T: 'static, M: 'static = ()>(
    StateMachine<FetchCore<T, M>>,
);

impl<T: 'static, M: 'static> Default for FetchStateMachine<T, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + 'static, M: Clone + 'static> Clone for FetchStateMachine<T, M> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: std::fmt::Debug + 'static, M: std::fmt::Debug + 'static> std::fmt::Debug
    for FetchStateMachine<T, M>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FetchStateMachine")
            .field(&self.view())
            .finish()
    }
}

impl<T: 'static, M: 'static> FetchStateMachine<T, M> {
    pub fn new() -> Self {
        Self(FetchCore::default().state_machine())
    }

    pub fn view(&self) -> FetchView<'_, T, M> {
        match self.0.state() {
            FetchState::Idle {} => FetchView::Idle,
            FetchState::Loading { requested_at } => FetchView::Loading {
                meta: self
                    .0
                    .inner()
                    .meta
                    .as_ref()
                    .expect("loading state carries metadata"),
                requested_at: *requested_at,
            },
            FetchState::Ready {} => FetchView::Ready(
                self.0
                    .inner()
                    .value
                    .as_ref()
                    .expect("ready state carries value"),
            ),
            FetchState::Failed { error } => FetchView::Failed(error.as_str()),
        }
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.0.state(), FetchState::Idle {})
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.0.state(), FetchState::Loading { .. })
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.0.state(), FetchState::Ready {})
    }

    pub fn is_failed(&self) -> bool {
        matches!(self.0.state(), FetchState::Failed { .. })
    }

    pub fn is_settled(&self) -> bool {
        self.is_ready() || self.is_failed()
    }

    pub fn loading_meta(&self) -> Option<&M> {
        self.is_loading()
            .then(|| self.0.inner().meta.as_ref())
            .flatten()
    }

    pub fn ready(&self) -> Option<&T> {
        self.is_ready()
            .then(|| self.0.inner().value.as_ref())
            .flatten()
    }

    /// Polls at `now`: transitions `Idle -> Loading` (or retries `Loading` once
    /// `retry` has elapsed) and returns `true` iff the caller should send a
    /// fetch request.
    pub fn poll(&mut self, meta: M, now: Instant, retry: Duration) -> bool {
        let mut ctx = FetchContext {
            meta: Some(meta),
            ..FetchContext::default()
        };
        self.0
            .handle_with_context(&FetchInput::Poll { now, retry }, &mut ctx);
        ctx.should_request
    }

    /// Resolves an in-flight `Loading` request into `Ready` or `Failed`.
    /// Unsolicited (`Idle`) or late (`Ready` / `Failed`) replies are ignored
    /// and return `false`.
    pub fn resolve(&mut self, result: Result<T, String>) -> bool {
        let mut ctx = FetchContext {
            payload: Some(result),
            ..FetchContext::default()
        };
        self.0.handle_with_context(&FetchInput::Resolve, &mut ctx);
        ctx.accepted
    }

    /// Unconditionally places the machine into `Ready` or `Failed` (for local
    /// or disk-cached seeds and broadcast updates).
    pub fn store(&mut self, result: Result<T, String>) {
        let mut ctx = FetchContext {
            payload: Some(result),
            ..FetchContext::default()
        };
        self.0.handle_with_context(&FetchInput::Store, &mut ctx);
    }
}

/// Polls `id` in `cache` at `now`, touching LRU only for settled entries or
/// when issuing a new/retried request, and leaving in-flight entries untouched
/// before `retry`.
pub fn poll_cached_fetch<T: 'static, M: 'static>(
    cache: &mut LruMap<FetchStateMachine<T, M>>,
    id: String,
    meta: M,
    now: Instant,
    retry: Duration,
) -> (&FetchStateMachine<T, M>, bool) {
    let touch = match cache.get(&id).map(FetchStateMachine::view) {
        Some(FetchView::Ready(_) | FetchView::Failed(_)) => true,
        Some(FetchView::Loading { requested_at, .. }) => {
            now.saturating_duration_since(requested_at) >= retry
        }
        Some(FetchView::Idle) | None => true,
    };
    if !touch {
        let entry = cache
            .get_mut_untouched(&id)
            .expect("in-flight entry exists");
        return (entry, false);
    }
    let entry = cache.get_or_insert_with(id, FetchStateMachine::new);
    let ask = entry.poll(meta, now, retry);
    (entry, ask)
}

/// How a terminal widget should update when drawn with `(bytes, size, live)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalFeedPlan<'a> {
    /// Keep the existing terminal, write `suffix` (possibly empty), and freeze
    /// it if `freeze_now` is true.
    Incremental { suffix: &'a [u8], freeze_now: bool },
    /// Rebuild the terminal from scratch with the full `bytes` at `size`.
    Reset,
}

/// Pure tracker of the bytes, `(cols, rows)` dimensions, and frozen state fed
/// to a cached terminal widget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalFeedState {
    fed: Vec<u8>,
    size: (u16, u16),
    frozen: bool,
}

impl TerminalFeedState {
    pub fn new(bytes: Vec<u8>, size: (u16, u16), live: bool) -> Self {
        Self {
            fed: bytes,
            size,
            frozen: !live,
        }
    }

    pub fn fed(&self) -> &[u8] {
        &self.fed
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// Computes whether `(bytes, size, live)` can be fed incrementally as a
    /// suffix or requires a full terminal reset, without mutating `self`.
    pub fn plan<'a>(
        &self,
        bytes: &'a [u8],
        size: (u16, u16),
        live: bool,
    ) -> TerminalFeedPlan<'a> {
        if self.size != size || !bytes.starts_with(&self.fed) {
            return TerminalFeedPlan::Reset;
        }
        let suffix = &bytes[self.fed.len()..];
        if self.frozen {
            if suffix.is_empty() {
                TerminalFeedPlan::Incremental {
                    suffix: &[],
                    freeze_now: false,
                }
            } else {
                TerminalFeedPlan::Reset
            }
        } else {
            TerminalFeedPlan::Incremental {
                suffix,
                freeze_now: !live,
            }
        }
    }

    /// Records that an incremental `suffix` write (and `live` flag) succeeded.
    pub fn commit_incremental(&mut self, suffix: &[u8], live: bool) {
        if !suffix.is_empty() {
            self.fed.extend_from_slice(suffix);
        }
        if !live {
            self.frozen = true;
        }
    }

    /// Plans and applies `(bytes, size, live)` in one step, updating `self` to
    /// reflect either the incremental suffix append or a full reset.
    pub fn advance<'a>(
        &mut self,
        bytes: &'a [u8],
        size: (u16, u16),
        live: bool,
    ) -> TerminalFeedPlan<'a> {
        if self.size == size && bytes.starts_with(&self.fed) {
            let offset = self.fed.len();
            let suffix = &bytes[offset..];
            if self.frozen {
                if suffix.is_empty() {
                    return TerminalFeedPlan::Incremental {
                        suffix: &[],
                        freeze_now: false,
                    };
                }
            } else {
                let freeze_now = !live;
                self.commit_incremental(suffix, live);
                return TerminalFeedPlan::Incremental { suffix, freeze_now };
            }
        }
        *self = Self::new(bytes.to_vec(), size, live);
        TerminalFeedPlan::Reset
    }
}

/// Pure cross-frame tracker of focusable plugin key areas, focus-epoch
/// transitions, `composer_anew` handoffs, and stranded/left-out focus.
#[derive(Debug, Clone)]
pub struct AreaFocusTracker<H = ()> {
    areas: LruMap<(H, Option<u64>)>,
    drawn: HashSet<String>,
    last_drawn: HashSet<String>,
    composer_anew: bool,
}

impl<H> Default for AreaFocusTracker<H> {
    fn default() -> Self {
        Self::new(MAX_AREAS)
    }
}

impl<H> AreaFocusTracker<H> {
    pub fn new(cap: usize) -> Self {
        Self {
            areas: LruMap::new(cap),
            drawn: HashSet::new(),
            last_drawn: HashSet::new(),
            composer_anew: false,
        }
    }

    pub fn len(&self) -> usize {
        self.areas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }

    pub fn composer_anew(&self) -> bool {
        self.composer_anew
    }

    pub fn set_composer_anew(&mut self, composer_anew: bool) {
        self.composer_anew = composer_anew;
    }

    pub fn is_drawn(&self, id: &str) -> bool {
        self.drawn.contains(id)
    }

    pub fn was_drawn_last_frame(&self, id: &str) -> bool {
        self.last_drawn.contains(id)
    }

    pub fn last_focus_epoch(&self, id: &str) -> Option<Option<u64>> {
        self.areas.get(id).map(|(_, last)| *last)
    }

    /// Records that `id` was drawn in the current frame with `focus`, creating
    /// its handle on first sight and returning `(&handle, should_focus)`.
    pub fn draw_area(
        &mut self,
        id: String,
        focus: Option<u64>,
        composer_anew: bool,
        make_handle: impl FnOnce() -> H,
    ) -> (&H, bool) {
        let anew = composer_anew
            || self.composer_anew
            || !self.last_drawn.contains(&id);
        self.drawn.insert(id.clone());
        let (handle, last) =
            self.areas.get_or_insert_with(id, || (make_handle(), None));
        let refocus = focus.is_some() && (focus != *last || anew);
        *last = focus;
        (&*handle, refocus)
    }

    /// Whether any tracked area currently holds focus according to `is_focused`.
    pub fn holds_keys(
        &self,
        mut is_focused: impl FnMut(&str, &H) -> bool,
    ) -> bool {
        self.areas
            .iter()
            .any(|(id, (handle, _))| is_focused(id, handle))
    }

    /// Whether any tracked area was omitted from the current frame (`!drawn`)
    /// while still holding focus according to `is_focused`.
    pub fn left_out(
        &self,
        mut is_focused: impl FnMut(&str, &H) -> bool,
    ) -> bool {
        self.areas.iter().any(|(id, (handle, _))| {
            !self.drawn.contains(id) && is_focused(id, handle)
        })
    }

    /// Rotates `drawn` into `last_drawn` to conclude a frame, returning whether
    /// focus was stranded in an area that the completed frame did not draw.
    pub fn finish_frame(
        &mut self,
        mut is_focused: impl FnMut(&str, &H) -> bool,
    ) -> bool {
        let drawn = std::mem::take(&mut self.drawn);
        let stranded = self.areas.iter().any(|(id, (handle, _))| {
            !drawn.contains(id) && is_focused(id, handle)
        });
        self.last_drawn = drawn;
        stranded
    }
}

impl AreaFocusTracker<()> {
    /// Toolkit-free convenience for recording a drawn area and learning whether
    /// it acquires focus.
    pub fn observe_area(
        &mut self,
        id: impl Into<String>,
        focus: Option<u64>,
    ) -> bool {
        self.draw_area(id.into(), focus, false, || ()).1
    }
}

/// One terminal's screen, and what it was fed.
struct Screen {
    view: Entity<TerminalView>,
    feed: TerminalFeedState,
}

/// Every tree widget's view in one window, by plugin and key.
pub struct TreeWidgets {
    screens: LruMap<Screen>,
    tickers: HashMap<String, Ticking>,
    pictures: LruMap<FetchStateMachine<std::sync::Arc<gpui::Image>, String>>,
    /// Each fetched tree: when it was asked for, until its answer comes.
    trees:
        LruMap<FetchStateMachine<std::sync::Arc<heiko_ui_plugin::tree::Node>>>,
    /// Each area that takes the keys: its focus handle, focus epoch, and
    /// cross-frame draw tracking.
    areas: AreaFocusTracker<gpui::FocusHandle>,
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
            areas: AreaFocusTracker::new(MAX_AREAS),
            composer_anew: false,
        }
    }
}

impl TreeWidgets {
    /// Whether the keys are in an area the last frame did not draw (its
    /// screen left, or its plugin drew it no more), where nothing takes
    /// them and no binding of the window reaches: the next frame begins.
    pub(crate) fn stranded(&mut self, window: &gpui::Window, cx: &App) -> bool {
        self.areas
            .finish_frame(|_, focus| focus.contains_focused(window, cx))
    }

    /// Whether the keys are in one of the areas.
    pub(crate) fn holds_keys(&self, window: &gpui::Window, cx: &App) -> bool {
        self.areas.holds_keys(|_, focus| {
            focus.is_focused(window) || focus.contains_focused(window, cx)
        })
    }

    /// Whether the keys are in an area the frame just drawn left out:
    /// its plugin drew it no more, as an ask once answered.
    pub(crate) fn left_out(&self, window: &gpui::Window) -> bool {
        // Once drawn without it, the area holds the keys yet is in no
        // tree the window dispatches to: only its own handle says so.
        self.areas.left_out(|_, focus| focus.is_focused(window))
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
        if self
            .trees
            .get(&id)
            .is_some_and(FetchStateMachine::is_loading)
        {
            let result = match reply.get("error").and_then(|e| e.as_str()) {
                Some(why) => Err(why.to_owned()),
                None => Ok(std::sync::Arc::new(
                    heiko_ui_plugin::tree::Node::read(&reply["tree"]),
                )),
            };
            if let Some(entry) = self.trees.get_touch(&id) {
                entry.resolve(result);
            }
            return;
        }
        let Some(mime) = self
            .pictures
            .get(&id)
            .and_then(FetchStateMachine::loading_meta)
            .cloned()
        else {
            return;
        };
        let data = reply.get("data").and_then(serde_json::Value::as_str);
        let picture = match (data, crate::attach::format_of(&mime)) {
            (Some(data), Some(format)) => {
                match base64::engine::general_purpose::STANDARD.decode(data) {
                    Ok(bytes) => Ok(std::sync::Arc::new(
                        gpui::Image::from_bytes(format, bytes),
                    )),
                    Err(error) => Err(error.to_string()),
                }
            }
            (Some(_), None) => Err(format!("cannot draw {mime}")),
            (None, _) => Err(reply
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("nothing came")
                .to_owned()),
        };
        if let Some(entry) = self.pictures.get_touch(&id) {
            entry.resolve(picture);
        }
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
        self.trees
            .get(&format!("{plugin}\u{0}{key}"))?
            .ready()
            .cloned()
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
    let (outcome, ask) = {
        let mut all = widgets.borrow_mut();
        let (entry, ask) =
            poll_cached_fetch(&mut all.trees, id, (), Instant::now(), RETRY);
        let outcome = match entry.view() {
            FetchView::Ready(tree) => Some(Ok(tree.clone())),
            FetchView::Failed(why) => Some(Err(why.to_owned())),
            FetchView::Idle | FetchView::Loading { .. } => None,
        };
        (outcome, ask)
    };
    if ask {
        handle.fetch(key.to_owned(), fetch.clone(), cx);
    }
    outcome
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
        let composer_anew = all.composer_anew;
        let (focus, refocus) =
            all.areas
                .draw_area(id, spec.focus, composer_anew, || cx.focus_handle());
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

/// Snapshot of a cached picture for rendering after dropping the cache borrow.
enum PictureRender {
    Loading,
    Ready(std::sync::Arc<gpui::Image>),
    Failed(String),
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
    let (picture, ask) = {
        let mut all = widgets.borrow_mut();
        let (entry, ask) = poll_cached_fetch(
            &mut all.pictures,
            id,
            spec.mime,
            Instant::now(),
            RETRY,
        );
        let picture = match entry.view() {
            FetchView::Ready(image) => PictureRender::Ready(image.clone()),
            FetchView::Failed(error) => PictureRender::Failed(error.to_owned()),
            FetchView::Idle | FetchView::Loading { .. } => {
                PictureRender::Loading
            }
        };
        (picture, ask)
    };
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
        PictureRender::Ready(image) => frame
            .child(
                gpui::img(image)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element(),
        PictureRender::Loading => frame
            .min_h(rems(4.))
            .bg(t.card)
            .child(mono("Loading the image…", Type::CAPTION, t.dim))
            .into_any_element(),
        PictureRender::Failed(error) => frame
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
    drawn: Rc<std::cell::Cell<Instant>>,
    _timer: gpui::Task<()>,
}

/// How long a ticker that is no longer drawn keeps its timer.
const SHOWN_FOR: Duration = Duration::from_secs(2);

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
        ticking.drawn.set(Instant::now());
        return text;
    }
    let drawn = Rc::new(std::cell::Cell::new(Instant::now()));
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
            cx.background_executor().timer(Duration::from_secs(1)).await;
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
            match screen.feed.plan(&spec.bytes, size, spec.live) {
                TerminalFeedPlan::Incremental { suffix, freeze_now } => Some((
                    screen.view.clone(),
                    spec.bytes.len() - suffix.len(),
                    freeze_now,
                )),
                TerminalFeedPlan::Reset => None,
            }
        })
    };
    let view = match kept {
        Some((view, offset, freeze_now)) => {
            let more = &spec.bytes[offset..];
            let fed_all = view.update(cx, |view, cx| {
                if view.is_frozen() {
                    return more.is_empty();
                }
                if !more.is_empty() && view.write(more, cx).is_err() {
                    return false;
                }
                if freeze_now || !spec.live {
                    let _ = view.freeze(cx);
                }
                true
            });
            if fed_all {
                let mut all = terminals.borrow_mut();
                if let Some(screen) = all.screens.get_mut_untouched(&id) {
                    screen.feed.commit_incremental(more, spec.live);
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
                    feed: TerminalFeedState::new(spec.bytes, size, spec.live),
                },
            );
            view
        }
    };
    Some(view)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, VecDeque};

    use hegel::{TestCase, generators as gs};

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

    // -----------------------------------------------------------------------
    // 1. LruMap unit tests + #[hegel::state_machine] differential oracle
    // -----------------------------------------------------------------------

    #[test]
    fn lru_evicts_least_recently_touched_and_untouched_access_does_not_promote()
    {
        let mut map = LruMap::new(2);
        map.insert("a".into(), 1);
        map.insert("b".into(), 2);
        // Untouched reads and mutations must NOT promote "a" past "b".
        assert_eq!(map.get("a"), Some(&1));
        *map.get_mut_untouched("a").unwrap() = 10;
        map.insert("c".into(), 3);
        assert_eq!(map.get("a"), None, "untouched 'a' is still LRU");
        assert_eq!(map.get("b"), Some(&2));
        assert_eq!(map.get("c"), Some(&3));

        // Touching "b" promotes it over "c".
        assert_eq!(map.get_touch("b"), Some(&mut 2));
        map.insert("d".into(), 4);
        assert_eq!(map.get("c"), None, "'c' was evicted after 'b' was touched");
        assert_eq!(map.get("b"), Some(&2));
        assert_eq!(map.get("d"), Some(&4));
    }

    #[test]
    fn lru_zero_capacity_clamps_to_one_and_overwriting_at_cap_evicts_nothing() {
        let mut tiny = LruMap::new(0);
        assert_eq!(tiny.capacity(), 1);
        tiny.insert("a".into(), 1);
        assert_eq!(tiny.len(), 1);
        tiny.insert("a".into(), 2);
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny.get("a"), Some(&2));
        *tiny.get_or_insert_with("b".into(), || 9) += 1;
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny.get("a"), None);
        assert_eq!(tiny.get("b"), Some(&10));
    }

    fn lru_keys() -> Vec<&'static str> {
        vec!["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7"]
    }

    /// Reference LRU queue ordered from front (oldest / next evicted) to back
    /// (most recently touched).
    struct LruModel {
        sut: LruMap<u32>,
        cap: usize,
        queue: VecDeque<(String, u32)>,
    }

    impl LruModel {
        fn new(cap: usize) -> Self {
            let sut = LruMap::new(cap);
            let cap = sut.capacity();
            Self {
                sut,
                cap,
                queue: VecDeque::new(),
            }
        }

        fn ref_get(&self, key: &str) -> Option<u32> {
            self.queue.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
        }
    }

    #[hegel::state_machine]
    impl LruModel {
        #[rule(weight = 3)]
        fn insert(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(lru_keys())).to_owned();
            let val = tc.draw(gs::integers::<u32>().max_value(1_000));
            self.sut.insert(key.clone(), val);
            if let Some(pos) = self.queue.iter().position(|(k, _)| *k == key) {
                self.queue.remove(pos);
            } else {
                while self.queue.len() >= self.cap {
                    self.queue.pop_front();
                }
            }
            self.queue.push_back((key, val));
        }

        #[rule(weight = 3)]
        fn get_or_insert_with(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(lru_keys())).to_owned();
            let fallback = tc.draw(gs::integers::<u32>().max_value(1_000));
            let delta = tc.draw(gs::integers::<u32>().max_value(10));
            let existed = self.ref_get(&key).is_some();
            let mut called = false;
            let slot = self.sut.get_or_insert_with(key.clone(), || {
                called = true;
                fallback
            });
            assert_eq!(called, !existed);
            *slot = slot.wrapping_add(delta);
            let expected_val = if let Some(pos) =
                self.queue.iter().position(|(k, _)| *k == key)
            {
                let (_, v) = self.queue.remove(pos).unwrap();
                v.wrapping_add(delta)
            } else {
                while self.queue.len() >= self.cap {
                    self.queue.pop_front();
                }
                fallback.wrapping_add(delta)
            };
            self.queue.push_back((key, expected_val));
        }

        #[rule(weight = 3)]
        fn get_touch(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(lru_keys()));
            let delta = tc.draw(gs::integers::<u32>().max_value(10));
            let got = self.sut.get_touch(key).map(|v| {
                *v = v.wrapping_add(delta);
                *v
            });
            let expected =
                self.queue.iter().position(|(k, _)| k == key).map(|pos| {
                    let (k, v) = self.queue.remove(pos).unwrap();
                    let next = v.wrapping_add(delta);
                    self.queue.push_back((k, next));
                    next
                });
            assert_eq!(got, expected);
        }

        #[rule(weight = 2)]
        fn get_mut_untouched(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(lru_keys()));
            let delta = tc.draw(gs::integers::<u32>().max_value(10));
            let got = self.sut.get_mut_untouched(key).map(|v| {
                *v = v.wrapping_add(delta);
                *v
            });
            let expected =
                self.queue.iter_mut().find(|(k, _)| k == key).map(|(_, v)| {
                    *v = v.wrapping_add(delta);
                    *v
                });
            assert_eq!(got, expected);
        }

        #[rule]
        fn clear(&mut self, _tc: TestCase) {
            self.sut.clear();
            self.queue.clear();
        }

        #[invariant(always_run)]
        fn matches_lru_queue(&self, _tc: TestCase) {
            assert_eq!(self.sut.len(), self.queue.len());
            assert!(self.sut.len() <= self.cap);
            for key in lru_keys() {
                assert_eq!(self.sut.get(key).copied(), self.ref_get(key));
            }
        }
    }

    #[hegel::test(test_cases = 250)]
    fn lru_map_matches_reference_lru_queue(tc: TestCase) {
        let cap = tc.draw(gs::integers::<usize>().max_value(6));
        hegel::stateful::machine(LruModel::new(cap))
            .steps(60)
            .run(tc);
    }

    // -----------------------------------------------------------------------
    // 2. FetchStateMachine unit tests + #[hegel::state_machine] model
    // -----------------------------------------------------------------------

    #[test]
    fn fetch_machine_ignores_unsolicited_and_late_resolutions() {
        let t0 = Instant::now();
        let mut machine = FetchStateMachine::<u32, &'static str>::new();
        assert_eq!(machine.view(), FetchView::Idle);
        assert!(!machine.resolve(Ok(7)), "unsolicited reply in Idle drops");
        assert_eq!(machine.view(), FetchView::Idle);

        assert!(machine.poll("image/png", t0, RETRY));
        assert_eq!(
            machine.view(),
            FetchView::Loading {
                meta: &"image/png",
                requested_at: t0,
            }
        );
        assert!(!machine.poll(
            "image/jpeg",
            t0 + Duration::from_secs(3),
            RETRY
        ));
        assert_eq!(machine.loading_meta(), Some(&"image/png"));

        assert!(machine.resolve(Ok(42)));
        assert_eq!(machine.view(), FetchView::Ready(&42));
        assert!(!machine.resolve(Err("late".into())), "late error drops");
        assert_eq!(machine.ready(), Some(&42));
        assert!(!machine.poll(
            "image/png",
            t0 + Duration::from_secs(99),
            RETRY
        ));
    }

    #[test]
    fn fetch_machine_retries_after_timeout_and_store_overrides_any_state() {
        let t0 = Instant::now();
        let mut machine = FetchStateMachine::<String, u8>::new();
        assert!(machine.poll(1, t0, RETRY));
        let before_timeout = t0 + RETRY - Duration::from_millis(1);
        assert!(!machine.poll(2, before_timeout, RETRY));
        assert_eq!(machine.loading_meta(), Some(&1));

        let at_timeout = t0 + RETRY;
        assert!(machine.poll(2, at_timeout, RETRY));
        assert_eq!(
            machine.view(),
            FetchView::Loading {
                meta: &2,
                requested_at: at_timeout,
            }
        );

        // `store` settles directly even from Idle or settled states.
        let mut seeded = FetchStateMachine::<&'static str>::new();
        seeded.store(Ok("cached"));
        assert_eq!(seeded.view(), FetchView::Ready(&"cached"));
        seeded.store(Err("corrupt".into()));
        assert_eq!(seeded.view(), FetchView::Failed("corrupt"));
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum RefFetch {
        Loading { meta: u8, at: Duration },
        Ready(u32),
        Failed(String),
    }

    struct CachedFetchModel {
        cache: LruMap<FetchStateMachine<u32, u8>>,
        cap: usize,
        start: Instant,
        clock: Duration,
        oracle: VecDeque<(String, RefFetch)>,
    }

    impl CachedFetchModel {
        fn new(cap: usize) -> Self {
            let cache = LruMap::new(cap);
            let cap = cache.capacity();
            Self {
                cache,
                cap,
                start: Instant::now(),
                clock: Duration::ZERO,
                oracle: VecDeque::new(),
            }
        }

        fn now(&self) -> Instant {
            self.start + self.clock
        }

        fn keys() -> Vec<&'static str> {
            vec!["a", "b", "c", "d", "e"]
        }

        fn oracle_touch(&mut self, key: &str, state: RefFetch) {
            if let Some(pos) = self.oracle.iter().position(|(k, _)| k == key) {
                self.oracle.remove(pos);
            } else {
                while self.oracle.len() >= self.cap {
                    self.oracle.pop_front();
                }
            }
            self.oracle.push_back((key.to_owned(), state));
        }
    }

    #[hegel::state_machine]
    impl CachedFetchModel {
        #[rule(weight = 4)]
        fn poll(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(Self::keys()));
            let meta = tc.draw(gs::integers::<u8>().max_value(4));
            let now = self.now();
            let (_, ask) = poll_cached_fetch(
                &mut self.cache,
                key.to_owned(),
                meta,
                now,
                RETRY,
            );
            let current = self
                .oracle
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, s)| s.clone());
            let expected_ask = match current {
                Some(state @ (RefFetch::Ready(_) | RefFetch::Failed(_))) => {
                    self.oracle_touch(key, state);
                    false
                }
                Some(RefFetch::Loading { at, .. })
                    if self.clock - at < RETRY =>
                {
                    false
                }
                Some(RefFetch::Loading { .. }) | None => {
                    self.oracle_touch(
                        key,
                        RefFetch::Loading {
                            meta,
                            at: self.clock,
                        },
                    );
                    true
                }
            };
            assert_eq!(ask, expected_ask);
        }

        #[rule(weight = 3)]
        fn reply(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(Self::keys()));
            let ok = tc.draw(gs::booleans());
            let value = tc.draw(gs::integers::<u32>().max_value(500));
            let result = if ok {
                Ok(value)
            } else {
                Err(format!("e{value}"))
            };
            let is_loading = self
                .cache
                .get(key)
                .is_some_and(FetchStateMachine::is_loading);
            if is_loading {
                let entry = self.cache.get_touch(key).unwrap();
                assert!(entry.resolve(result.clone()));
            } else if let Some(entry) = self.cache.get_mut_untouched(key) {
                assert!(!entry.resolve(result.clone()));
            }
            let oracle_loading = matches!(
                self.oracle.iter().find(|(k, _)| k == key).map(|(_, s)| s),
                Some(RefFetch::Loading { .. })
            );
            assert_eq!(is_loading, oracle_loading);
            if oracle_loading {
                let settled = match result {
                    Ok(v) => RefFetch::Ready(v),
                    Err(e) => RefFetch::Failed(e),
                };
                self.oracle_touch(key, settled);
            }
        }

        #[rule]
        fn wait(&mut self, tc: TestCase) {
            let ms = tc.draw(gs::integers::<u64>().max_value(15_000));
            self.clock += Duration::from_millis(ms);
        }

        #[invariant(always_run)]
        fn matches_oracle(&self, _tc: TestCase) {
            assert_eq!(self.cache.len(), self.oracle.len());
            assert!(self.cache.len() <= self.cap);
            for key in Self::keys() {
                let got = self.cache.get(key).map(FetchStateMachine::view);
                let expected =
                    self.oracle.iter().find(|(k, _)| k == key).map(|(_, s)| {
                        match s {
                            RefFetch::Loading { meta, at } => {
                                FetchView::Loading {
                                    meta,
                                    requested_at: self.start + *at,
                                }
                            }
                            RefFetch::Ready(v) => FetchView::Ready(v),
                            RefFetch::Failed(e) => {
                                FetchView::Failed(e.as_str())
                            }
                        }
                    });
                assert_eq!(got, expected, "key {key}");
            }
        }
    }

    #[hegel::test(test_cases = 250)]
    fn fetch_state_machine_and_lru_cache_match_oracle(tc: TestCase) {
        let cap = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        hegel::stateful::machine(CachedFetchModel::new(cap))
            .steps(60)
            .run(tc);
    }

    // -----------------------------------------------------------------------
    // 3. TerminalFeedState unit tests + #[hegel::state_machine] model
    // -----------------------------------------------------------------------

    #[test]
    fn terminal_feed_appends_suffix_until_frozen_and_resets_on_divergence() {
        let mut feed = TerminalFeedState::new(b"ab".to_vec(), (80, 24), true);
        assert!(!feed.is_frozen());
        assert_eq!(
            feed.advance(b"abcd", (80, 24), true),
            TerminalFeedPlan::Incremental {
                suffix: b"cd",
                freeze_now: false,
            }
        );
        assert_eq!(feed.fed(), b"abcd");

        // Process exits with one final suffix: incremental + freeze_now.
        assert_eq!(
            feed.advance(b"abcdef", (80, 24), false),
            TerminalFeedPlan::Incremental {
                suffix: b"ef",
                freeze_now: true,
            }
        );
        assert!(feed.is_frozen());

        // Redrawing unchanged frozen output reuses the view without resetting.
        assert_eq!(
            feed.advance(b"abcdef", (80, 24), false),
            TerminalFeedPlan::Incremental {
                suffix: b"",
                freeze_now: false,
            }
        );

        // New output arriving after freeze forces a clean reset.
        assert_eq!(
            feed.advance(b"abcdef!", (80, 24), true),
            TerminalFeedPlan::Reset
        );
        assert!(!feed.is_frozen());
        assert_eq!(feed.fed(), b"abcdef!");

        // Resize or prefix mismatch also forces a reset.
        assert_eq!(
            feed.advance(b"abcdef!", (100, 24), true),
            TerminalFeedPlan::Reset
        );
        assert_eq!(feed.size(), (100, 24));
        assert_eq!(
            feed.advance(b"xyz", (100, 24), true),
            TerminalFeedPlan::Reset
        );
        assert_eq!(feed.fed(), b"xyz");
    }

    struct TerminalFeedModel {
        sut: TerminalFeedState,
        screen_bytes: Vec<u8>,
        screen_size: (u16, u16),
        screen_frozen: bool,
    }

    impl TerminalFeedModel {
        fn new(bytes: Vec<u8>, size: (u16, u16), live: bool) -> Self {
            Self {
                sut: TerminalFeedState::new(bytes.clone(), size, live),
                screen_bytes: bytes,
                screen_size: size,
                screen_frozen: !live,
            }
        }

        fn drive(&mut self, next_bytes: Vec<u8>, size: (u16, u16), live: bool) {
            let can_append = self.screen_size == size
                && next_bytes.starts_with(&self.screen_bytes)
                && (!self.screen_frozen
                    || next_bytes.len() == self.screen_bytes.len());
            let plan = self.sut.advance(&next_bytes, size, live);
            if can_append {
                let expected_suffix = &next_bytes[self.screen_bytes.len()..];
                let expected_freeze = !self.screen_frozen && !live;
                assert_eq!(
                    plan,
                    TerminalFeedPlan::Incremental {
                        suffix: expected_suffix,
                        freeze_now: expected_freeze,
                    }
                );
                self.screen_bytes.extend_from_slice(expected_suffix);
                if expected_freeze {
                    self.screen_frozen = true;
                }
            } else {
                assert_eq!(plan, TerminalFeedPlan::Reset);
                self.screen_bytes = next_bytes;
                self.screen_size = size;
                self.screen_frozen = !live;
            }
        }
    }

    #[hegel::state_machine]
    impl TerminalFeedModel {
        #[rule(weight = 4)]
        fn append(&mut self, tc: TestCase) {
            let extra = tc.draw(gs::vecs(gs::integers::<u8>()).max_size(12));
            let live = tc.draw(gs::booleans());
            let mut next = self.screen_bytes.clone();
            next.extend_from_slice(&extra);
            self.drive(next, self.screen_size, live);
        }

        #[rule(weight = 2)]
        fn redraw_same(&mut self, tc: TestCase) {
            let live = if self.screen_frozen {
                false
            } else {
                tc.draw(gs::booleans())
            };
            self.drive(self.screen_bytes.clone(), self.screen_size, live);
        }

        #[rule(weight = 2)]
        fn resize(&mut self, tc: TestCase) {
            let cols =
                tc.draw(gs::integers::<u16>().min_value(10).max_value(120));
            let rows =
                tc.draw(gs::integers::<u16>().min_value(2).max_value(40));
            let live = tc.draw(gs::booleans());
            self.drive(self.screen_bytes.clone(), (cols, rows), live);
        }

        #[rule(weight = 2)]
        fn diverge_prefix(&mut self, tc: TestCase) {
            let fresh = tc.draw(gs::vecs(gs::integers::<u8>()).max_size(20));
            let live = tc.draw(gs::booleans());
            self.drive(fresh, self.screen_size, live);
        }

        #[invariant(always_run)]
        fn screen_matches_feed(&self, _tc: TestCase) {
            assert_eq!(self.sut.fed(), self.screen_bytes.as_slice());
            assert_eq!(self.sut.size(), self.screen_size);
            assert_eq!(self.sut.is_frozen(), self.screen_frozen);
        }
    }

    #[hegel::test(test_cases = 250)]
    fn terminal_feed_state_keeps_screen_in_sync_without_false_resets(
        tc: TestCase,
    ) {
        let initial = tc.draw(gs::vecs(gs::integers::<u8>()).max_size(12));
        let cols = tc.draw(gs::integers::<u16>().min_value(20).max_value(100));
        let rows = tc.draw(gs::integers::<u16>().min_value(4).max_value(30));
        let live = tc.draw(gs::booleans());
        hegel::stateful::machine(TerminalFeedModel::new(
            initial,
            (cols, rows),
            live,
        ))
        .steps(50)
        .run(tc);
    }

    // -----------------------------------------------------------------------
    // 4. AreaFocusTracker unit tests + #[hegel::state_machine] model
    // -----------------------------------------------------------------------

    #[test]
    fn area_focus_reacquires_on_epoch_change_screen_return_and_composer_anew() {
        let mut tracker = AreaFocusTracker::new(8);
        // Frame 1: drawn without focus epoch -> does not take focus.
        assert!(!tracker.observe_area("ask", None));
        assert!(!tracker.finish_frame(|_, ()| false));

        // Frame 2: epoch Some(1) arrives -> takes focus.
        assert!(tracker.observe_area("ask", Some(1)));
        assert!(!tracker.finish_frame(|id, ()| id == "ask"));

        // Frame 3: still drawn with same epoch Some(1) -> does not steal focus.
        assert!(!tracker.observe_area("ask", Some(1)));
        // Composer slot newly replaced -> takes focus even with same epoch!
        tracker.set_composer_anew(true);
        assert!(tracker.observe_area("ask", Some(1)));
        tracker.set_composer_anew(false);
        assert!(!tracker.finish_frame(|id, ()| id == "ask"));

        // Frame 4: "ask" is omitted while holding focus -> left_out & stranded!
        assert!(tracker.holds_keys(|id, ()| id == "ask"));
        assert!(tracker.left_out(|id, ()| id == "ask"));
        assert!(tracker.finish_frame(|id, ()| id == "ask"));

        // Frame 5: "ask" screen returns with the SAME epoch Some(1) -> takes
        // focus again because it was absent from last_drawn!
        assert!(tracker.observe_area("ask", Some(1)));
    }

    struct AreaFocusModel {
        sut: AreaFocusTracker<()>,
        cap: usize,
        lru: VecDeque<(String, Option<u64>)>,
        drawn: BTreeSet<String>,
        last_drawn: BTreeSet<String>,
        composer_anew: bool,
        focused: Option<String>,
    }

    impl AreaFocusModel {
        fn new(cap: usize) -> Self {
            let sut = AreaFocusTracker::new(cap);
            let cap = cap.max(1);
            Self {
                sut,
                cap,
                lru: VecDeque::new(),
                drawn: BTreeSet::new(),
                last_drawn: BTreeSet::new(),
                composer_anew: false,
                focused: None,
            }
        }

        fn ids() -> Vec<&'static str> {
            vec!["a0", "a1", "a2", "a3", "a4", "a5"]
        }
    }

    #[hegel::state_machine]
    impl AreaFocusModel {
        #[rule(weight = 4)]
        fn draw(&mut self, tc: TestCase) {
            let id = tc.draw(gs::sampled_from(Self::ids())).to_owned();
            let focus =
                tc.draw(gs::optional(gs::integers::<u64>().max_value(3)));
            let anew = self.composer_anew || !self.last_drawn.contains(&id);
            self.drawn.insert(id.clone());
            let prev = if let Some(pos) =
                self.lru.iter().position(|(k, _)| *k == id)
            {
                let (_, last) = self.lru.remove(pos).unwrap();
                last
            } else {
                while self.lru.len() >= self.cap {
                    self.lru.pop_front();
                }
                None
            };
            let expected_refocus = focus.is_some() && (focus != prev || anew);
            self.lru.push_back((id.clone(), focus));

            let got_refocus = self.sut.observe_area(id.clone(), focus);
            assert_eq!(got_refocus, expected_refocus, "area {id}");
            if got_refocus {
                self.focused = Some(id);
            }
        }

        #[rule]
        fn set_composer_anew(&mut self, tc: TestCase) {
            let anew = tc.draw(gs::booleans());
            self.composer_anew = anew;
            self.sut.set_composer_anew(anew);
        }

        #[rule]
        fn user_clicks(&mut self, tc: TestCase) {
            self.focused = tc
                .draw(gs::optional(gs::sampled_from(Self::ids())))
                .map(str::to_owned);
        }

        #[rule(weight = 2)]
        fn end_frame(&mut self, _tc: TestCase) {
            let focused = self.focused.clone();
            let expected_stranded = focused.as_deref().is_some_and(|f| {
                self.lru.iter().any(|(k, _)| k == f) && !self.drawn.contains(f)
            });
            let stranded = self
                .sut
                .finish_frame(|id, ()| focused.as_deref() == Some(id));
            assert_eq!(stranded, expected_stranded);
            self.last_drawn = std::mem::take(&mut self.drawn);
            if stranded {
                self.focused = None;
            }
        }

        #[invariant(always_run)]
        fn matches_reference(&self, _tc: TestCase) {
            assert_eq!(self.sut.len(), self.lru.len());
            assert!(self.sut.len() <= self.cap);
            assert_eq!(self.sut.composer_anew(), self.composer_anew);
            let focused = self.focused.as_deref();
            let in_lru =
                focused.is_some_and(|f| self.lru.iter().any(|(k, _)| k == f));
            assert_eq!(
                self.sut.holds_keys(|id, ()| focused == Some(id)),
                in_lru
            );
            assert_eq!(
                self.sut.left_out(|id, ()| focused == Some(id)),
                in_lru && !self.drawn.contains(focused.unwrap())
            );
            for id in Self::ids() {
                assert_eq!(self.sut.is_drawn(id), self.drawn.contains(id));
                assert_eq!(
                    self.sut.was_drawn_last_frame(id),
                    self.last_drawn.contains(id)
                );
                let expected_epoch = self
                    .lru
                    .iter()
                    .find(|(k, _)| k == id)
                    .map(|(_, last)| *last);
                assert_eq!(self.sut.last_focus_epoch(id), expected_epoch);
            }
        }
    }

    #[hegel::test(test_cases = 250)]
    fn area_focus_tracker_matches_frame_focus_model(tc: TestCase) {
        let cap = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
        hegel::stateful::machine(AreaFocusModel::new(cap))
            .steps(60)
            .run(tc);
    }
}
