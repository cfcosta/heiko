//! Exclusive use of a session. A resume holds a claim while preparing an
//! attempt. After RunEnd the attempt can still be cancelled during storage,
//! but it no longer accepts steering.

use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
};

use heiko_agent::agent::Prompt;

/// A stale release or completion must only affect its own attempt.
pub(super) fn number() -> u64 {
    static NUMBERS: AtomicU64 = AtomicU64::new(0);
    NUMBERS.fetch_add(1, Ordering::Relaxed) + 1
}

pub(super) enum Phase {
    Starting,
    Running(VecDeque<Prompt>),
    Finishing,
}

#[derive(Default)]
pub(super) enum Turn<C> {
    #[default]
    Idle,
    Claimed(u64),
    Active {
        id: u64,
        control: C,
        phase: Phase,
    },
}

impl<C> Turn<C> {
    pub(super) fn is_free(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub(super) fn claim(&mut self, claim: u64) -> bool {
        if !self.is_free() {
            return false;
        }
        *self = Self::Claimed(claim);
        true
    }

    pub(super) fn release(&mut self, claim: u64) {
        if matches!(self, Self::Claimed(id) if *id == claim) {
            *self = Self::Idle;
        }
    }

    pub(super) fn start(&mut self, id: u64, control: C) {
        *self = Self::Active {
            id,
            control,
            phase: Phase::Starting,
        };
    }

    /// Read receipts and terminal events arrive in the same order as the
    /// control channel. A late event cannot consume input from a newer turn.
    /// A control exists for cancellation during the first write. Only the
    /// stored turn can accept input, even if the same chat was open earlier.
    pub(super) fn stored(&mut self, turn: u64) {
        if let Self::Active { id, phase, .. } = self
            && *id == turn
            && matches!(phase, Phase::Starting)
        {
            *phase = Phase::Running(VecDeque::new());
        }
    }

    pub(super) fn read(&mut self, turn: u64) -> Option<Prompt> {
        match self {
            Self::Active {
                id,
                phase: Phase::Running(pending),
                ..
            } if *id == turn => pending.pop_front(),
            _ => None,
        }
    }

    pub(super) fn admit(&mut self, prompt: &Prompt) -> Option<&C> {
        match self {
            Self::Active {
                control,
                phase: Phase::Running(pending),
                ..
            } => {
                pending.push_back(prompt.clone());
                Some(control)
            }
            _ => None,
        }
    }

    pub(super) fn end(&mut self, turn: u64) -> VecDeque<Prompt> {
        if let Self::Active { id, phase, .. } = self
            && *id == turn
            && let Phase::Running(pending) =
                std::mem::replace(phase, Phase::Finishing)
        {
            return pending;
        }
        VecDeque::new()
    }
    pub(super) fn finish(&mut self, turn: u64) {
        if matches!(self, Self::Active { id, .. } if *id == turn) {
            *self = Self::Idle;
        }
    }

    pub(super) fn control(&self) -> Option<&C> {
        match self {
            Self::Active { control, .. } => Some(control),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn steerable(&self) -> Option<&C> {
        match self {
            Self::Active {
                control,
                phase: Phase::Running(_),
                ..
            } => Some(control),
            _ => None,
        }
    }

    pub(super) fn is_ending(&self) -> bool {
        matches!(
            self,
            Self::Active {
                phase: Phase::Finishing,
                ..
            }
        )
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    /// Resumes and turns of one run, the late ones too: a turn's end and
    /// teardown arriving after the next turn started, a resume releasing
    /// after it started its turn, and claims while a turn goes on.
    struct Turns {
        turn: Turn<u64>,
        next: u64,
        /// The model: the resume that has the run, and the turn going on.
        claim: Option<u64>,
        going: Option<(u64, bool)>,
        /// Every number handed out, for stale ones to draw from.
        handed: Vec<u64>,
    }

    impl Turns {
        fn number(&mut self) -> u64 {
            self.next += 1;
            self.handed.push(self.next);
            self.next
        }

        fn any_handed(&self, tc: &TestCase) -> Option<u64> {
            (!self.handed.is_empty()).then(|| {
                let at = tc.draw(
                    gs::integers::<usize>().max_value(self.handed.len() - 1),
                );
                self.handed[at]
            })
        }
    }

    #[hegel::state_machine]
    impl Turns {
        #[rule(weight = 3)]
        fn claim(&mut self, _tc: TestCase) {
            let claim = self.number();
            let free = self.claim.is_none() && self.going.is_none();
            assert_eq!(self.turn.claim(claim), free, "one at a time");
            if free {
                self.claim = Some(claim);
            }
        }

        #[rule]
        fn release(&mut self, tc: TestCase) {
            let Some(claim) = self.any_handed(&tc) else {
                return;
            };
            self.turn.release(claim);
            if self.claim == Some(claim) {
                self.claim = None;
            }
        }

        /// The resume that has the run starts its turn.
        #[rule(weight = 2)]
        fn start(&mut self, _tc: TestCase) {
            if self.claim.is_none() {
                return;
            }
            let turn = self.number();
            self.turn.start(turn, turn);
            self.turn.stored(turn);
            self.claim = None;
            self.going = Some((turn, false));
        }

        #[rule(weight = 2)]
        fn end(&mut self, tc: TestCase) {
            let Some(turn) = self.any_handed(&tc) else {
                return;
            };
            self.turn.end(turn);
            if let Some((going, ended)) = &mut self.going
                && *going == turn
            {
                *ended = true;
            }
        }

        #[rule(weight = 2)]
        fn finish(&mut self, tc: TestCase) {
            let Some(turn) = self.any_handed(&tc) else {
                return;
            };
            self.turn.finish(turn);
            if self.going.is_some_and(|(going, _)| going == turn) {
                self.going = None;
            }
        }

        #[invariant]
        fn the_turn_is_the_model(&mut self, _tc: TestCase) {
            let going = self
                .turn
                .control()
                .map(|control| (*control, self.turn.is_ending()));
            assert_eq!(
                self.turn.steerable().copied(),
                self.going.and_then(|(n, ended)| (!ended).then_some(n))
            );
            assert_eq!(going, self.going, "only its own turn is cleared");
            assert_eq!(
                self.turn.is_free(),
                self.claim.is_none() && self.going.is_none()
            );
        }
    }

    #[hegel::test(test_cases = 200)]
    fn a_run_has_one_turn_or_one_resume_at_a_time(tc: TestCase) {
        hegel::stateful::machine(Turns {
            turn: Turn::default(),
            next: 0,
            claim: None,
            going: None,
            handed: Vec::new(),
        })
        .steps(30)
        .run(tc);
    }

    #[test]
    fn a_failed_start_never_accepts_an_input() {
        let mut turn = Turn::default();
        let prompt = Prompt::new("hello");
        turn.start(1, "first");
        assert_eq!(turn.control(), Some(&"first"));
        assert!(turn.admit(&prompt).is_none());
        turn.finish(1);
        turn.start(2, "second");
        turn.stored(1);
        assert!(turn.admit(&prompt).is_none());
        turn.stored(2);
        assert_eq!(turn.admit(&prompt), Some(&"second"));
        turn.stored(2);
        assert_eq!(turn.end(2).len(), 1);
    }

    #[test]
    fn a_turn_returns_only_the_inputs_it_never_read() {
        let mut turn = Turn::default();
        turn.start(1, "first");
        turn.stored(1);
        let human = Prompt::new("same");
        let wake = Prompt::background("same");
        let mut next = Prompt::new("same");
        next.request = Some(heiko_agent::event::RequestId::fresh());
        for input in [&human, &wake, &next] {
            assert_eq!(turn.admit(input).copied(), Some("first"));
        }
        assert_eq!(turn.read(1), Some(human.clone()));
        assert_eq!(turn.end(1), [wake, next]);
        assert_eq!(turn.admit(&human), None);
        assert!(turn.end(1).is_empty());
        turn.finish(1);
        turn.start(2, "second");
        turn.stored(2);
        turn.admit(&human).unwrap();
        assert!(turn.read(1).is_none());
        assert!(turn.end(1).is_empty());
        assert_eq!(turn.read(2), Some(human));
    }

    /// The case found: a turn's teardown, late, cleared the turn that
    /// started after it.
    #[test]
    fn a_turn_done_late_leaves_the_next_turn_going() {
        let mut turn = Turn::default();
        assert!(turn.claim(1));
        turn.start(2, "first");
        turn.stored(2);
        turn.end(2);
        assert!(turn.is_ending());
        // Its `RunEnd` went by; before its teardown, a resume starts the
        // next turn.
        turn.finish(2);
        assert!(turn.claim(3));
        turn.start(4, "second");
        turn.stored(4);
        turn.end(2);
        turn.finish(2);
        assert_eq!(turn.control().copied(), Some("second"));
        assert!(turn.steerable().is_some());
    }

    /// The case found: two resumes of an idle run both passed the check.
    #[test]
    fn a_second_resume_of_an_idle_run_is_refused() {
        let mut turn = Turn::<u32>::default();
        assert!(turn.claim(1));
        assert!(!turn.claim(2));
        turn.release(2);
        assert!(!turn.claim(3), "a refused resume releases nothing");
        turn.release(1);
        assert!(turn.claim(4));
    }
}
