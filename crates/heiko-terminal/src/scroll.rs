//! [`Scroller`]: which rows of a terminal a view shows.
//!
//! A window is in one of two states: it follows the end (its top is
//! always the last full page, however the rows or the window change),
//! or it is pinned at a top row of its own. Whatever leaves it at the
//! last full page makes it follow again; whatever moves it off pins it.

use std::ops::Range;

use statig::{
    Outcome::{self, Handled, Transition},
    blocking::State as _,
    state_machine,
};

/// Where to scroll a view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTo {
    /// The oldest row.
    Top,
    /// The last row, and keep following new output.
    Bottom,
    /// This row at the top of the view.
    Row(usize),
}

/// What changes a window: the rows, its height, or where it is.
enum Move {
    Total(usize),
    Visible(usize),
    By(isize),
    To(ScrollTo),
}

/// How many rows there are and how many the window shows: what both
/// states share.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Rows {
    total: usize,
    visible: usize,
}

#[state_machine(
    initial = "State::following()",
    state(derive(Debug, Clone, Copy, PartialEq, Eq))
)]
impl Rows {
    /// At the end, and staying there: new rows and a resized window
    /// keep the top at the last full page.
    #[state]
    fn following(&mut self, event: &Move) -> Outcome<State> {
        match *event {
            Move::Total(total) => {
                self.total = total;
                Handled
            }
            Move::Visible(visible) => {
                self.visible = visible;
                Handled
            }
            Move::By(rows) => {
                self.settle(self.max_top().saturating_add_signed(rows))
            }
            Move::To(to) => self.settle(self.target(to)),
        }
    }

    /// Scrolled back to `top`, which stays put as rows come, within
    /// bounds. Always above the last full page: there, it follows.
    #[state]
    fn pinned(&mut self, top: &mut usize, event: &Move) -> Outcome<State> {
        match *event {
            Move::Total(total) => {
                self.total = total;
                self.settle(*top)
            }
            Move::Visible(visible) => {
                self.visible = visible;
                self.settle(*top)
            }
            Move::By(rows) => self.settle(top.saturating_add_signed(rows)),
            Move::To(to) => self.settle(self.target(to)),
        }
    }
}

impl Rows {
    /// The highest a top can be: the last full page.
    fn max_top(&self) -> usize {
        self.total.saturating_sub(self.visible)
    }

    /// The top `to` asks for, before it is kept within bounds.
    fn target(&self, to: ScrollTo) -> usize {
        match to {
            ScrollTo::Top => 0,
            ScrollTo::Bottom => self.max_top(),
            ScrollTo::Row(row) => row,
        }
    }

    /// The state of a window with `top`, kept within bounds: at the
    /// last full page it follows; above it, it is pinned there.
    fn settle(&self, top: usize) -> Outcome<State> {
        let top = top.min(self.max_top());
        if top == self.max_top() {
            Transition(State::following())
        } else {
            Transition(State::pinned(top))
        }
    }
}

/// A window of `visible` rows over `total`.
///
/// The window never starts past the last full page, so it is always
/// full once there are enough rows. It follows the end exactly when it
/// is there: it starts there, and is there again whenever it is
/// scrolled back, or the rows or the window change so that it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scroller {
    rows: Rows,
    state: State,
}

impl Scroller {
    pub fn new(visible: usize) -> Self {
        Self {
            rows: Rows { total: 0, visible },
            state: State::following(),
        }
    }

    /// Rows in all.
    pub fn total(&self) -> usize {
        self.rows.total
    }

    /// Rows the window shows at most.
    pub fn visible(&self) -> usize {
        self.rows.visible
    }

    /// The first row shown.
    pub fn top(&self) -> usize {
        match self.state {
            State::Following {} => self.rows.max_top(),
            State::Pinned { top } => top,
        }
    }

    /// Whether the window follows the end: it is there.
    pub fn follows(&self) -> bool {
        matches!(self.state, State::Following {})
    }

    /// The highest `top` can be: the last full page.
    pub fn max_top(&self) -> usize {
        self.rows.max_top()
    }

    /// The rows shown.
    pub fn range(&self) -> Range<usize> {
        let top = self.top();
        top..top.saturating_add(self.rows.visible).min(self.rows.total)
    }

    /// Whether there are more rows than the window shows.
    pub fn scrolls(&self) -> bool {
        self.rows.total > self.rows.visible
    }

    /// Sets how many rows there are. A window that follows the end moves
    /// with it; any other keeps its top, within bounds.
    pub fn set_total(&mut self, total: usize) {
        self.take(&Move::Total(total));
    }

    /// Sets how many rows the window shows.
    pub fn set_visible(&mut self, visible: usize) {
        self.take(&Move::Visible(visible));
    }

    /// Scrolls by `rows` (negative is up). Returns whether the window
    /// moved.
    pub fn scroll_by(&mut self, rows: isize) -> bool {
        self.take(&Move::By(rows))
    }

    /// Scrolls to `to`. Returns whether the window moved.
    pub fn scroll_to(&mut self, to: ScrollTo) -> bool {
        self.take(&Move::To(to))
    }

    /// The scrollbar's thumb on a track `track` long: its offset and
    /// length, at least `min` long. `None` when nothing scrolls.
    pub fn thumb(&self, track: f32, min: f32) -> Option<(f32, f32)> {
        if !self.scrolls() || track <= 0.0 {
            return None;
        }
        let len = (track * self.rows.visible as f32 / self.rows.total as f32)
            .max(min)
            .min(track);
        let offset = if self.max_top() == 0 {
            0.0
        } else {
            (track - len) * self.top() as f32 / self.max_top() as f32
        };
        Some((offset, len))
    }

    /// The top row that puts the thumb at `offset` on a track `track`
    /// long, with a thumb `len` long: for dragging it.
    pub fn top_at(&self, offset: f32, track: f32, len: f32) -> usize {
        let room = track - len;
        if room <= 0.0 {
            return 0;
        }
        let share = (offset / room).clamp(0.0, 1.0);
        (share * self.max_top() as f32).round() as usize
    }

    /// Runs `event` through the state machine. Returns whether the top
    /// row changed.
    ///
    /// The state is driven by hand rather than through
    /// `statig::blocking::StateMachine`, which is not `Copy`: a view
    /// copies its scroller into every frame it draws. The machine has
    /// no superstates and no entry or exit actions, so taking the
    /// handler's transition is all `StateMachine` would do.
    fn take(&mut self, event: &Move) -> bool {
        let before = self.top();
        if let Transition(next) =
            self.state.call_handler(&mut self.rows, event, &mut ())
        {
            self.state = next;
        }
        self.top() != before
    }
}
