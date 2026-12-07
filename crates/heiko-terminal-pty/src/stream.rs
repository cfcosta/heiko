//! The terminal thread's bookkeeping, without I/O or clocks of its own:
//! when a preview of the screen is due ([`Preview`]), and the raw
//! output a run keeps to replay ([`Capture`]).

use std::time::{Duration, Instant};

use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

/// What the terminal thread tells [`Preview`], with the time it
/// happened.
#[derive(Debug, Clone, Copy)]
enum Beat {
    /// A chunk of output reached the terminal.
    Output(Instant),
    /// The wait [`Preview::wait`] asked for ran out.
    Waited(Instant),
}

impl Beat {
    fn at(self) -> Instant {
        match self {
            Beat::Output(at) | Beat::Waited(at) => at,
        }
    }
}

/// How often a preview may go out: what both states share.
struct Previews {
    interval: Duration,
}

#[state_machine(
    initial = "State::current(None)",
    state(derive(Debug, Clone, Copy, PartialEq, Eq))
)]
impl Previews {
    /// The last preview (sent at `shown_at`, if any was) shows all the
    /// output: none is due, and the thread waits for output with no
    /// deadline.
    #[state]
    fn current(
        &mut self,
        shown_at: &mut Option<Instant>,
        context: &mut bool,
        event: &Beat,
    ) -> Outcome<State> {
        match *event {
            Beat::Output(at) => match self.show(*shown_at, at, context) {
                Some(next) => Transition(next),
                None => Transition(State::stale(*shown_at)),
            },
            Beat::Waited(_) => Handled,
        }
    }

    /// Output came after the last preview: one goes out as soon as the
    /// interval since `shown_at` has passed.
    #[state]
    fn stale(
        &mut self,
        shown_at: &mut Option<Instant>,
        context: &mut bool,
        event: &Beat,
    ) -> Outcome<State> {
        match self.show(*shown_at, event.at(), context) {
            Some(next) => Transition(next),
            None => Handled,
        }
    }
}

impl Previews {
    /// At `at`, with output not yet shown: a preview goes out (and
    /// `context` says so) if the last was at least an interval ago.
    fn show(
        &self,
        shown_at: Option<Instant>,
        at: Instant,
        context: &mut bool,
    ) -> Option<State> {
        let due = shown_at.is_none_or(|shown| {
            at.saturating_duration_since(shown) >= self.interval
        });
        due.then(|| {
            *context = true;
            State::current(Some(at))
        })
    }
}

/// When the terminal thread sends a preview of the screen: after output
/// arrives, at most once per interval, and never with nothing new.
pub(crate) struct Preview(StateMachine<Previews>);

impl Preview {
    pub(crate) fn new(interval: Duration) -> Self {
        Self(Previews { interval }.state_machine())
    }

    /// Output reached the terminal at `at`. True when a preview is to
    /// go out now.
    pub(crate) fn output(&mut self, at: Instant) -> bool {
        self.take(Beat::Output(at))
    }

    /// The wait [`Preview::wait`] asked for ran out at `at`. True when
    /// a preview is to go out now.
    pub(crate) fn waited(&mut self, at: Instant) -> bool {
        self.take(Beat::Waited(at))
    }

    /// How long to wait for more output, at `now`, before calling
    /// [`Preview::waited`]. `None`: no preview is due, so wait for
    /// output with no deadline.
    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        match *self.0.state() {
            State::Current { .. } => None,
            State::Stale { shown_at } => {
                Some(shown_at.map_or(Duration::ZERO, |shown| {
                    self.0
                        .inner()
                        .interval
                        .saturating_sub(now.saturating_duration_since(shown))
                }))
            }
        }
    }

    fn take(&mut self, beat: Beat) -> bool {
        let mut show = false;
        self.0.handle_with_context(&beat, &mut show);
        show
    }
}

/// The raw output a run keeps for its replay: all of it while the total
/// fits `cap`, and none of it from the first chunk that does not (the
/// replay is then a snapshot of the end state instead).
#[derive(Debug)]
pub(crate) struct Capture {
    cap: usize,
    /// `None` once the output outgrew `cap`.
    raw: Option<Vec<u8>>,
}

impl Capture {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap,
            raw: Some(Vec::new()),
        }
    }

    /// Keeps `bytes` after what came before, if the total still fits.
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        if let Some(raw) = &mut self.raw {
            if raw.len() + bytes.len() <= self.cap {
                raw.extend_from_slice(bytes);
            } else {
                self.raw = None;
            }
        }
    }

    /// Every byte pushed, in order; `None` if they outgrew the cap.
    pub(crate) fn into_raw(self) -> Option<Vec<u8>> {
        self.raw
    }
}

#[cfg(test)]
mod tests {
    //! [`Preview`] and [`Capture`] against reference models: the flags
    //! and the buffer the terminal thread kept before they were
    //! machines.

    use hegel::{TestCase, generators as gs};

    use super::*;

    const INTERVAL: Duration = Duration::from_millis(100);

    /// The terminal thread's old bookkeeping, as flags: a preview is
    /// due after output, and goes out once the interval since the last
    /// one has passed.
    #[derive(Debug, Default)]
    struct FlagPreview {
        due: bool,
        last: Option<Instant>,
    }

    impl FlagPreview {
        fn check(&mut self, at: Instant) -> bool {
            let show = self.due
                && self
                    .last
                    .is_none_or(|last| at.duration_since(last) >= INTERVAL);
            if show {
                self.last = Some(at);
                self.due = false;
            }
            show
        }
    }

    struct PreviewTest {
        sut: Preview,
        model: FlagPreview,
        now: Instant,
        /// When each preview went out, in order.
        shown: Vec<Instant>,
        /// Whether output came after the last preview.
        unshown_output: bool,
    }

    impl PreviewTest {
        fn new() -> Self {
            Self {
                sut: Preview::new(INTERVAL),
                model: FlagPreview::default(),
                now: Instant::now(),
                shown: Vec::new(),
                unshown_output: false,
            }
        }

        fn advance(&mut self, tc: &TestCase) {
            let ms = tc.draw(gs::integers::<u64>().max_value(250));
            self.now += Duration::from_millis(ms);
        }

        fn record(&mut self, show: bool) {
            if show {
                self.shown.push(self.now);
                self.unshown_output = false;
            }
        }
    }

    #[hegel::state_machine]
    impl PreviewTest {
        /// A chunk of output arrives after some time.
        #[rule(weight = 3)]
        fn output(&mut self, tc: TestCase) {
            self.advance(&tc);
            self.model.due = true;
            let expected = self.model.check(self.now);
            let show = self.sut.output(self.now);
            assert_eq!(show, expected, "output at {:?}", self.now);
            self.unshown_output = true;
            self.record(show);
        }

        /// The thread wakes after the wait the machine asked for, or
        /// earlier (a spurious wake), or with no deadline, later.
        #[rule(weight = 2)]
        fn wait(&mut self, tc: TestCase) {
            match self.sut.wait(self.now) {
                Some(wait) => {
                    let early = tc.draw(gs::booleans());
                    self.now += if early { wait / 2 } else { wait };
                }
                None => self.advance(&tc),
            }
            let expected = self.model.check(self.now);
            let show = self.sut.waited(self.now);
            assert_eq!(show, expected, "wake at {:?}", self.now);
            self.record(show);
        }

        /// Previews are an interval apart at least.
        #[invariant(always_run)]
        fn previews_are_spaced(&self, _tc: TestCase) {
            for pair in self.shown.windows(2) {
                assert!(pair[1].duration_since(pair[0]) >= INTERVAL);
            }
        }

        /// A deadline is pending exactly while output is unshown, and
        /// it is never further off than one interval.
        #[invariant(always_run)]
        fn waits_only_for_unshown_output(&self, _tc: TestCase) {
            match self.sut.wait(self.now) {
                Some(wait) => {
                    assert!(self.unshown_output);
                    assert!(wait <= INTERVAL);
                }
                None => assert!(!self.unshown_output),
            }
            assert_eq!(self.model.due, self.unshown_output);
        }
    }

    #[hegel::test(test_cases = 300)]
    fn previews_follow_the_flag_model(tc: TestCase) {
        hegel::stateful::machine(PreviewTest::new())
            .steps(60)
            .run(tc);
    }

    /// The first output shows at once; a burst within the interval
    /// waits for its end, and one preview covers it.
    #[test]
    fn a_burst_shows_once_its_interval_is_over() {
        let start = Instant::now();
        let mut preview = Preview::new(INTERVAL);
        assert_eq!(preview.wait(start), None);
        assert!(preview.output(start));
        assert_eq!(preview.wait(start), None);
        let soon = start + Duration::from_millis(30);
        assert!(!preview.output(soon));
        assert!(!preview.output(soon + Duration::from_millis(10)));
        assert_eq!(preview.wait(soon), Some(Duration::from_millis(70)));
        assert!(!preview.waited(soon + Duration::from_millis(69)));
        assert!(preview.waited(start + INTERVAL));
        assert_eq!(preview.wait(start + INTERVAL), None);
    }

    /// A wake with nothing new sends nothing, however late.
    #[test]
    fn waking_with_nothing_new_shows_nothing() {
        let start = Instant::now();
        let mut preview = Preview::new(INTERVAL);
        assert!(!preview.waited(start + Duration::from_secs(5)));
        assert!(preview.output(start + Duration::from_secs(6)));
        assert!(!preview.waited(start + Duration::from_secs(60)));
    }

    /// Output exactly one interval after the last preview shows at once.
    #[test]
    fn output_one_interval_later_shows_at_once() {
        let start = Instant::now();
        let mut preview = Preview::new(INTERVAL);
        assert!(preview.output(start));
        assert!(preview.output(start + INTERVAL));
    }

    /// Chunks pushed one by one into a capture: a stream of all of them
    /// while they fit, nothing once they do not, and never anything
    /// again after that.
    #[hegel::test(test_cases = 300)]
    fn a_capture_keeps_everything_or_nothing(tc: TestCase) {
        let cap = tc.draw(gs::integers::<usize>().max_value(64));
        let chunks: Vec<Vec<u8>> = tc.draw(
            gs::vecs(gs::vecs(gs::integers::<u8>()).max_size(24)).max_size(12),
        );
        let mut capture = Capture::new(cap);
        let mut all = Vec::new();
        let mut overflowed = false;
        for chunk in &chunks {
            capture.push(chunk);
            all.extend_from_slice(chunk);
            overflowed |= all.len() > cap;
        }
        match capture.into_raw() {
            Some(raw) => {
                assert!(!overflowed);
                assert_eq!(raw, all);
            }
            None => assert!(overflowed),
        }
    }

    /// Output that fills the cap exactly is all kept; one byte more is
    /// not, and empty chunks change nothing either way.
    #[test]
    fn a_capture_holds_exactly_its_cap() {
        let mut capture = Capture::new(4);
        capture.push(b"");
        capture.push(b"ab");
        capture.push(b"");
        capture.push(b"cd");
        assert_eq!(capture.into_raw(), Some(b"abcd".to_vec()));

        let mut capture = Capture::new(4);
        capture.push(b"abcd");
        capture.push(b"e");
        capture.push(b"");
        assert_eq!(capture.into_raw(), None);
    }

    /// A zero cap keeps only empty output.
    #[test]
    fn a_zero_cap_keeps_only_nothing() {
        let mut capture = Capture::new(0);
        capture.push(b"");
        assert_eq!(capture.into_raw(), Some(Vec::new()));
        let mut capture = Capture::new(0);
        capture.push(b"x");
        assert_eq!(capture.into_raw(), None);
    }
}
