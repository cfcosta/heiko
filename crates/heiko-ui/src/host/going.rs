//! A run going on in this session ([`super::Host`]): working, then, once
//! its `RunEnd` went by, ending while its outcome is stored. Generic
//! over how it is steered and cancelled, which it keeps throughout.

use std::sync::atomic::{AtomicU64, Ordering};

use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

/// What happens to a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    /// Its `RunEnd` went by.
    End,
}

/// How to steer and cancel a run, kept whichever state it is in.
pub(crate) struct Runs<C> {
    control: C,
}

#[state_machine(initial = "State::live()")]
impl<C: 'static> Runs<C> {
    /// Working: it reads what it is steered with.
    #[state]
    fn live(event: &Input) -> Outcome<State> {
        match event {
            Input::End => Transition(State::ending()),
        }
    }

    /// It stops in a moment: it reads nothing more, and can still be
    /// cancelled.
    #[state]
    fn ending(event: &Input) -> Outcome<State> {
        match event {
            Input::End => Handled,
        }
    }
}

/// One run going on.
pub(crate) struct Run<C: 'static>(StateMachine<Runs<C>>);

impl<C: 'static> Run<C> {
    pub(crate) fn live(control: C) -> Self {
        Self(Runs { control }.state_machine())
    }

    /// Its end went by.
    pub(crate) fn end(&mut self) {
        self.0.handle(&Input::End);
    }

    /// How to cancel it.
    pub(crate) fn control(&self) -> &C {
        &self.0.inner().control
    }

    /// How to steer it, while it works.
    pub(crate) fn steerable(&self) -> Option<&C> {
        matches!(self.0.state(), State::Live {}).then(|| self.control())
    }

    pub(crate) fn is_ending(&self) -> bool {
        matches!(self.0.state(), State::Ending {})
    }
}

/// A number no other turn or resume of this process has: what a late
/// end or release names, so it touches only its own.
pub(crate) fn number() -> u64 {
    static NUMBERS: AtomicU64 = AtomicU64::new(0);
    NUMBERS.fetch_add(1, Ordering::Relaxed) + 1
}

/// Who has a run: the turn going on, by its number, or a resume that
/// took it to start one. One at a time, so two resumes of an idle run
/// cannot both start a turn, and a turn that is done clears only itself,
/// never the turn that started after it.
pub(crate) struct Turn<C: 'static> {
    going: Option<(u64, Run<C>)>,
    claim: Option<u64>,
}

impl<C: 'static> Default for Turn<C> {
    fn default() -> Self {
        Self {
            going: None,
            claim: None,
        }
    }
}

impl<C: 'static> Turn<C> {
    /// Takes the run for the resume numbered `claim`, unless a turn goes
    /// on or another resume has it.
    pub(crate) fn claim(&mut self, claim: u64) -> bool {
        if self.going.is_some() || self.claim.is_some() {
            return false;
        }
        self.claim = Some(claim);
        true
    }

    /// The resume numbered `claim` started nothing.
    pub(crate) fn release(&mut self, claim: u64) {
        if self.claim == Some(claim) {
            self.claim = None;
        }
    }

    /// Turn `turn` starts, steered and cancelled through `control`; the
    /// resume that had the run, if one did, is done with it.
    pub(crate) fn start(&mut self, turn: u64, control: C) {
        self.claim = None;
        self.going = Some((turn, Run::live(control)));
    }

    /// Turn `turn`'s end went by.
    pub(crate) fn end(&mut self, turn: u64) {
        if let Some((going, run)) = &mut self.going
            && *going == turn
        {
            run.end();
        }
    }

    /// Turn `turn` is done, its outcome stored.
    pub(crate) fn finish(&mut self, turn: u64) {
        if self.going.as_ref().is_some_and(|(going, _)| *going == turn) {
            self.going = None;
        }
    }

    /// The turn going on, if one does.
    pub(crate) fn going(&self) -> Option<&Run<C>> {
        self.going.as_ref().map(|(_, run)| run)
    }

    /// Whether nothing has the run: no turn, and no resume starting one.
    pub(crate) fn is_free(&self) -> bool {
        self.going.is_none() && self.claim.is_none()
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
                .going()
                .map(|run| (*run.control(), run.is_ending()));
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

    /// The case found: a turn's teardown, late, cleared the turn that
    /// started after it.
    #[test]
    fn a_turn_done_late_leaves_the_next_turn_going() {
        let mut turn = Turn::default();
        assert!(turn.claim(1));
        turn.start(2, "first");
        turn.end(2);
        assert!(turn.going().is_some_and(Run::is_ending));
        // Its `RunEnd` went by; before its teardown, a resume starts the
        // next turn.
        turn.finish(2);
        assert!(turn.claim(3));
        turn.start(4, "second");
        turn.end(2);
        turn.finish(2);
        assert_eq!(turn.going().map(|run| *run.control()), Some("second"));
        assert!(turn.going().and_then(Run::steerable).is_some());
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

    /// A run's ends and steers in any order (an end twice, a steer
    /// after the end), against what each must do.
    struct Going {
        run: Run<u32>,
        control: u32,
        ended: bool,
    }

    #[hegel::state_machine]
    impl Going {
        #[rule]
        fn end(&mut self, _tc: TestCase) {
            self.run.end();
            self.ended = true;
        }

        #[rule(weight = 2)]
        fn steer(&mut self, _tc: TestCase) {
            let steered = self.run.steerable().copied();
            assert_eq!(
                steered,
                (!self.ended).then_some(self.control),
                "only a working run reads a steer"
            );
        }

        #[invariant]
        fn the_run_is_the_model(&mut self, _tc: TestCase) {
            assert_eq!(
                *self.run.control(),
                self.control,
                "it can be cancelled"
            );
            assert_eq!(self.run.is_ending(), self.ended);
        }
    }

    #[hegel::test(test_cases = 100)]
    fn a_run_reads_steers_only_while_it_works(tc: TestCase) {
        let control = tc.draw(gs::integers::<u32>());
        hegel::stateful::machine(Going {
            run: Run::live(control),
            control,
            ended: false,
        })
        .steps(10)
        .run(tc);
    }
}
