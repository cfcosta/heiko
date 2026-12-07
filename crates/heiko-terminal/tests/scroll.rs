//! [`Scroller`]'s follow and pin states against the arithmetic it
//! replaced: a window is a top row over `total` rows, clamped to the
//! last full page, and it follows exactly when it is at that page.

use hegel::{TestCase, generators as gs};
use heiko_terminal::{ScrollTo, Scroller};

/// The reference: the window as three numbers, the way `Scroller` kept
/// it before its states were explicit.
#[derive(Debug, Clone, Copy)]
struct Window {
    total: usize,
    visible: usize,
    top: usize,
}

impl Window {
    fn max_top(&self) -> usize {
        self.total.saturating_sub(self.visible)
    }

    fn follows(&self) -> bool {
        self.top == self.max_top()
    }

    /// Changes the rows or the window with `change`: a window at the
    /// end stays there, any other keeps its top within bounds.
    fn resize(&mut self, change: impl FnOnce(&mut Self)) {
        let follows = self.follows();
        change(self);
        self.top = if follows {
            self.max_top()
        } else {
            self.top.min(self.max_top())
        };
    }

    fn move_to(&mut self, top: usize) -> bool {
        let top = top.min(self.max_top());
        let moved = top != self.top;
        self.top = top;
        moved
    }
}

struct ScrollTest {
    sut: Scroller,
    model: Window,
}

#[hegel::state_machine]
impl ScrollTest {
    /// Output adds rows to the scrollback.
    #[rule(weight = 3)]
    fn grow(&mut self, tc: TestCase) {
        let rows = tc.draw(gs::integers::<usize>().max_value(60));
        let total = self.model.total + rows;
        self.sut.set_total(total);
        self.model.resize(|window| window.total = total);
    }

    /// The scrollback is trimmed or the terminal cleared.
    #[rule]
    fn shrink(&mut self, tc: TestCase) {
        let total =
            tc.draw(gs::integers::<usize>().max_value(self.model.total));
        self.sut.set_total(total);
        self.model.resize(|window| window.total = total);
    }

    /// The view is resized, to nothing at all too.
    #[rule]
    fn resize(&mut self, tc: TestCase) {
        let visible = tc.draw(gs::integers::<usize>().max_value(50));
        self.sut.set_visible(visible);
        self.model.resize(|window| window.visible = visible);
    }

    /// The wheel moves a few rows either way.
    #[rule(weight = 3)]
    fn wheel(&mut self, tc: TestCase) {
        let rows =
            tc.draw(gs::integers::<isize>().min_value(-80).max_value(80));
        let moved = self.sut.scroll_by(rows);
        let expected = self
            .model
            .move_to(self.model.top.saturating_add_signed(rows));
        assert_eq!(moved, expected, "scroll by {rows}");
    }

    /// Home, End, or a jump to a row (a scrollbar drag), possibly past
    /// the end.
    #[rule(weight = 2)]
    fn jump(&mut self, tc: TestCase) {
        let to = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => ScrollTo::Top,
            1 => ScrollTo::Bottom,
            _ => ScrollTo::Row(tc.draw(gs::integers::<usize>().max_value(400))),
        };
        let moved = self.sut.scroll_to(to);
        let top = match to {
            ScrollTo::Top => 0,
            ScrollTo::Bottom => self.model.max_top(),
            ScrollTo::Row(row) => row,
        };
        assert_eq!(moved, self.model.move_to(top), "scroll to {to:?}");
        if to == ScrollTo::Bottom {
            assert!(self.sut.follows());
        }
    }

    /// The machine shows the same window as the arithmetic.
    #[invariant(always_run)]
    fn matches_the_reference(&self, _tc: TestCase) {
        assert_eq!(self.sut.total(), self.model.total);
        assert_eq!(self.sut.visible(), self.model.visible);
        assert_eq!(self.sut.top(), self.model.top, "{:?}", self.sut);
        assert_eq!(self.sut.follows(), self.model.follows());
    }

    /// The window starts within the rows, is as full as it can be, and
    /// follows exactly when it is at the last full page.
    #[invariant(always_run)]
    fn stays_in_bounds(&self, _tc: TestCase) {
        let sut = &self.sut;
        assert!(sut.top() <= sut.max_top());
        assert_eq!(sut.range().len(), sut.visible().min(sut.total()));
        assert_eq!(sut.follows(), sut.top() == sut.max_top());
        assert_eq!(sut.scrolls(), sut.max_top() > 0);
    }
}

#[hegel::test(test_cases = 300)]
fn the_scroller_matches_its_reference(tc: TestCase) {
    let visible = tc.draw(gs::integers::<usize>().max_value(50));
    let test = ScrollTest {
        sut: Scroller::new(visible),
        model: Window {
            total: 0,
            visible,
            top: 0,
        },
    };
    hegel::stateful::machine(test).steps(60).run(tc);
}

/// A window pinned above the end keeps its top row as output grows
/// under it: what it shows does not move.
#[test]
fn a_pinned_window_keeps_its_top_as_rows_grow() {
    let mut scroller = Scroller::new(10);
    scroller.set_total(30);
    assert!(scroller.scroll_to(ScrollTo::Row(5)));
    assert!(!scroller.follows());
    scroller.set_total(1_000);
    assert_eq!(scroller.top(), 5);
    assert_eq!(scroller.range(), 5..15);
    assert!(!scroller.follows());
}

/// A following window moves with the rows, and a pinned one that the
/// rows shrink under lands at the end and follows again.
#[test]
fn shrinking_under_a_pinned_window_makes_it_follow() {
    let mut scroller = Scroller::new(10);
    scroller.set_total(100);
    assert_eq!(scroller.top(), 90);
    scroller.scroll_to(ScrollTo::Row(40));
    scroller.set_total(45);
    assert_eq!(scroller.top(), 35);
    assert!(scroller.follows());
    scroller.set_total(60);
    assert_eq!(scroller.top(), 50);
}

/// A window no rows tall shows nothing, its last full page is the end,
/// and it follows there; scrolling it up pins it.
#[test]
fn a_zero_height_window_clamps_to_the_end() {
    let mut scroller = Scroller::new(0);
    scroller.set_total(20);
    assert_eq!(scroller.max_top(), 20);
    assert_eq!(scroller.top(), 20);
    assert!(scroller.range().is_empty());
    assert!(scroller.follows());
    assert!(scroller.scroll_by(-3));
    assert_eq!(scroller.top(), 17);
    assert!(!scroller.follows());
    assert!(!scroller.scroll_to(ScrollTo::Row(17)));
}

/// A window taller than every row has nowhere to scroll: Home is End,
/// and nothing moves it off the end.
#[test]
fn a_window_over_all_the_rows_cannot_be_pinned() {
    let mut scroller = Scroller::new(40);
    scroller.set_total(40);
    assert!(!scroller.scrolls());
    assert!(!scroller.scroll_to(ScrollTo::Top));
    assert!(!scroller.scroll_by(-10));
    assert!(scroller.follows());
    assert_eq!(scroller.range(), 0..40);
    assert_eq!(scroller.thumb(200.0, 16.0), None);
}

/// A jump past the last full page lands on it and follows.
#[test]
fn a_jump_past_the_end_follows() {
    let mut scroller = Scroller::new(10);
    scroller.set_total(50);
    scroller.scroll_to(ScrollTo::Top);
    assert!(!scroller.follows());
    assert!(scroller.scroll_to(ScrollTo::Row(1_000)));
    assert_eq!(scroller.top(), 40);
    assert!(scroller.follows());
}
