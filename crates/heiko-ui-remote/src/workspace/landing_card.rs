//! Per-run UI landing-card `statig` state machine ([`LandingCard`]) and
//! normalized table ([`LandingCards`]).
//!
//! Enforces that in-flight `Landing` and `Dropping` operations cannot be
//! clobbered by late preview responses or conflicting drop confirmations, and
//! prunes `Closed` entries automatically.

use std::collections::{HashMap, HashSet};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::vcs::Landing;
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use super::LandingState;

enum CardInput {
    RequestPreview,
    PreviewArrived(Result<Landing, String>),
    StartLanding,
    FinishLandingOk,
    FinishLandingErr(String),
    AskDrop,
    StartDropping,
    FinishDroppingOk,
    FinishDroppingErr(String),
    Cancel,
}

#[derive(Default)]
struct Card;

#[state_machine(initial = "State::closed()")]
impl Card {
    #[state]
    fn closed(event: &CardInput) -> Outcome<State> {
        match event {
            CardInput::RequestPreview => Transition(State::previewing()),
            CardInput::PreviewArrived(result) => {
                Transition(State::preview(LandingState::Preview(
                    result.clone(),
                )))
            }
            CardInput::StartLanding => Transition(State::landing()),
            CardInput::FinishLandingErr(err)
            | CardInput::FinishDroppingErr(err) => {
                Transition(State::preview(LandingState::Preview(Err(
                    err.clone(),
                ))))
            }
            CardInput::AskDrop => Transition(State::confirm_drop()),
            CardInput::StartDropping => Transition(State::dropping()),
            CardInput::FinishLandingOk
            | CardInput::FinishDroppingOk
            | CardInput::Cancel => Handled,
        }
    }

    #[state]
    fn previewing(event: &CardInput) -> Outcome<State> {
        match event {
            CardInput::RequestPreview => Handled,
            CardInput::PreviewArrived(result) => {
                Transition(State::preview(LandingState::Preview(
                    result.clone(),
                )))
            }
            CardInput::StartLanding => Transition(State::landing()),
            CardInput::FinishLandingErr(err)
            | CardInput::FinishDroppingErr(err) => {
                Transition(State::preview(LandingState::Preview(Err(
                    err.clone(),
                ))))
            }
            CardInput::AskDrop => Transition(State::confirm_drop()),
            CardInput::StartDropping => Transition(State::dropping()),
            CardInput::FinishLandingOk
            | CardInput::FinishDroppingOk
            | CardInput::Cancel => Transition(State::closed()),
        }
    }

    #[state]
    fn preview(state: &mut LandingState, event: &CardInput) -> Outcome<State> {
        match event {
            CardInput::RequestPreview => Transition(State::previewing()),
            CardInput::PreviewArrived(result) => {
                *state = LandingState::Preview(result.clone());
                Handled
            }
            CardInput::StartLanding => Transition(State::landing()),
            CardInput::FinishLandingErr(err)
            | CardInput::FinishDroppingErr(err) => {
                *state = LandingState::Preview(Err(err.clone()));
                Handled
            }
            CardInput::AskDrop => Transition(State::confirm_drop()),
            CardInput::StartDropping => Transition(State::dropping()),
            CardInput::FinishLandingOk
            | CardInput::FinishDroppingOk
            | CardInput::Cancel => Transition(State::closed()),
        }
    }

    #[state]
    fn landing(event: &CardInput) -> Outcome<State> {
        match event {
            CardInput::FinishLandingOk | CardInput::Cancel => {
                Transition(State::closed())
            }
            CardInput::FinishLandingErr(err) => {
                Transition(State::preview(LandingState::Preview(Err(
                    err.clone(),
                ))))
            }
            // In-flight landing cannot be clobbered by a late preview or drop.
            CardInput::RequestPreview
            | CardInput::PreviewArrived(_)
            | CardInput::StartLanding
            | CardInput::AskDrop
            | CardInput::StartDropping
            | CardInput::FinishDroppingOk
            | CardInput::FinishDroppingErr(_) => Handled,
        }
    }

    #[state]
    fn confirm_drop(event: &CardInput) -> Outcome<State> {
        match event {
            CardInput::RequestPreview => Transition(State::previewing()),
            CardInput::PreviewArrived(result) => {
                Transition(State::preview(LandingState::Preview(
                    result.clone(),
                )))
            }
            CardInput::StartLanding => Transition(State::landing()),
            CardInput::FinishLandingErr(err)
            | CardInput::FinishDroppingErr(err) => {
                Transition(State::preview(LandingState::Preview(Err(
                    err.clone(),
                ))))
            }
            CardInput::AskDrop => Handled,
            CardInput::StartDropping => Transition(State::dropping()),
            CardInput::FinishLandingOk
            | CardInput::FinishDroppingOk
            | CardInput::Cancel => Transition(State::closed()),
        }
    }

    #[state]
    fn dropping(event: &CardInput) -> Outcome<State> {
        match event {
            CardInput::FinishDroppingOk | CardInput::Cancel => {
                Transition(State::closed())
            }
            CardInput::FinishDroppingErr(err) => {
                Transition(State::preview(LandingState::Preview(Err(
                    err.clone(),
                ))))
            }
            // In-flight drop cannot be clobbered by a late preview or land.
            CardInput::RequestPreview
            | CardInput::PreviewArrived(_)
            | CardInput::StartLanding
            | CardInput::FinishLandingOk
            | CardInput::FinishLandingErr(_)
            | CardInput::AskDrop
            | CardInput::StartDropping => Handled,
        }
    }
}

static PREVIEWING: LandingState = LandingState::Previewing;
static LANDING: LandingState = LandingState::Landing;
static CONFIRM_DROP: LandingState = LandingState::ConfirmDrop;
static DROPPING: LandingState = LandingState::Dropping;

struct LandingCard(StateMachine<Card>);

impl Default for LandingCard {
    fn default() -> Self {
        Self(Card.state_machine())
    }
}

impl LandingCard {
    fn is_closed(&self) -> bool {
        matches!(self.0.state(), State::Closed {})
    }

    fn as_state(&self) -> Option<&LandingState> {
        match self.0.state() {
            State::Closed {} => None,
            State::Previewing {} => Some(&PREVIEWING),
            State::Preview { state } => Some(state),
            State::Landing {} => Some(&LANDING),
            State::ConfirmDrop {} => Some(&CONFIRM_DROP),
            State::Dropping {} => Some(&DROPPING),
        }
    }
}

/// Normalized per-run table of [`LandingCard`] state machines.
///
/// Closed cards are pruned automatically so the map holds only active cards.
#[derive(Default)]
pub(crate) struct LandingCards {
    entries: HashMap<RunId, LandingCard>,
}

impl LandingCards {
    fn apply(&mut self, run: &RunId, input: CardInput) {
        let card = self.entries.entry(run.clone()).or_default();
        card.0.handle(&input);
        if card.is_closed() {
            self.entries.remove(run);
        }
    }

    pub(crate) fn request_preview(&mut self, run: &RunId) {
        self.apply(run, CardInput::RequestPreview);
    }

    pub(crate) fn preview_arrived(
        &mut self,
        run: &RunId,
        preview: Result<Landing, String>,
    ) {
        self.apply(run, CardInput::PreviewArrived(preview));
    }

    pub(crate) fn start_landing(&mut self, run: &RunId) {
        self.apply(run, CardInput::StartLanding);
    }

    /// Marks `run`'s landing complete and returns whether this window had
    /// actively initiated it (`LandingState::Landing`).
    pub(crate) fn finish_landing_ok(&mut self, run: &RunId) -> bool {
        let asked = matches!(self.get(run), Some(LandingState::Landing));
        if let Some(card) = self.entries.get_mut(run) {
            card.0.handle(&CardInput::FinishLandingOk);
            if card.is_closed() {
                self.entries.remove(run);
            }
        }
        asked
    }

    pub(crate) fn finish_landing_err(&mut self, run: &RunId, error: String) {
        self.apply(run, CardInput::FinishLandingErr(error));
    }

    pub(crate) fn ask_drop(&mut self, run: &RunId) {
        self.apply(run, CardInput::AskDrop);
    }

    pub(crate) fn start_dropping(&mut self, run: &RunId) {
        self.apply(run, CardInput::StartDropping);
    }

    /// Marks `run`'s drop complete and returns whether this window had
    /// actively initiated it (`LandingState::Dropping`).
    pub(crate) fn finish_dropping_ok(&mut self, run: &RunId) -> bool {
        let asked = matches!(self.get(run), Some(LandingState::Dropping));
        if let Some(card) = self.entries.get_mut(run) {
            card.0.handle(&CardInput::FinishDroppingOk);
            if card.is_closed() {
                self.entries.remove(run);
            }
        }
        asked
    }

    pub(crate) fn finish_dropping_err(&mut self, run: &RunId, error: String) {
        self.apply(run, CardInput::FinishDroppingErr(error));
    }

    pub(crate) fn cancel(&mut self, run: &RunId) {
        if let Some(card) = self.entries.get_mut(run) {
            card.0.handle(&CardInput::Cancel);
            if card.is_closed() {
                self.entries.remove(run);
            }
        }
    }

    pub(crate) fn retain_live(&mut self, live: &HashSet<&RunId>) {
        self.entries.retain(|id, _| live.contains(id));
    }

    pub(crate) fn contains(&self, run: &RunId) -> bool {
        self.entries.contains_key(run)
    }

    pub(crate) fn get(&self, run: &RunId) -> Option<&LandingState> {
        self.entries.get(run).and_then(LandingCard::as_state)
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn empty_landing() -> Landing {
        Landing {
            head: String::new(),
            changes: Vec::new(),
            conflicts: Vec::new(),
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Phase {
        Closed,
        Previewing,
        Preview,
        Landing,
        ConfirmDrop,
        Dropping,
    }

    struct LandingCardModel {
        cards: LandingCards,
        run: RunId,
        phase: Phase,
    }

    impl LandingCardModel {
        fn new() -> Self {
            Self {
                cards: LandingCards::default(),
                run: RunId("fork-1".into()),
                phase: Phase::Closed,
            }
        }

        fn check(&self) {
            let actual = match self.cards.get(&self.run) {
                None => Phase::Closed,
                Some(LandingState::Previewing) => Phase::Previewing,
                Some(LandingState::Preview(_)) => Phase::Preview,
                Some(LandingState::Landing) => Phase::Landing,
                Some(LandingState::ConfirmDrop) => Phase::ConfirmDrop,
                Some(LandingState::Dropping) => Phase::Dropping,
            };
            assert_eq!(actual, self.phase);
            assert_eq!(
                self.cards.entries.is_empty(),
                self.phase == Phase::Closed
            );
        }
    }

    #[hegel::state_machine]
    impl LandingCardModel {
        #[rule(weight = 3)]
        fn request_preview(&mut self, _tc: TestCase) {
            self.cards.request_preview(&self.run);
            if !matches!(self.phase, Phase::Landing | Phase::Dropping) {
                self.phase = Phase::Previewing;
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn preview_arrived(&mut self, tc: TestCase) {
            let ok = tc.draw(gs::booleans());
            let res = if ok {
                Ok(empty_landing())
            } else {
                Err("conflict".into())
            };
            self.cards.preview_arrived(&self.run, res);
            if !matches!(self.phase, Phase::Landing | Phase::Dropping) {
                self.phase = Phase::Preview;
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn start_landing(&mut self, _tc: TestCase) {
            self.cards.start_landing(&self.run);
            if !matches!(self.phase, Phase::Landing | Phase::Dropping) {
                self.phase = Phase::Landing;
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn finish_landing_ok(&mut self, _tc: TestCase) {
            let asked = self.cards.finish_landing_ok(&self.run);
            assert_eq!(asked, self.phase == Phase::Landing);
            if self.phase != Phase::Dropping {
                self.phase = Phase::Closed;
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn finish_landing_err(&mut self, _tc: TestCase) {
            self.cards.finish_landing_err(&self.run, "boom".into());
            if self.phase != Phase::Dropping {
                self.phase = Phase::Preview;
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn ask_drop(&mut self, _tc: TestCase) {
            self.cards.ask_drop(&self.run);
            if !matches!(self.phase, Phase::Landing | Phase::Dropping) {
                self.phase = Phase::ConfirmDrop;
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn start_dropping(&mut self, _tc: TestCase) {
            self.cards.start_dropping(&self.run);
            if !matches!(self.phase, Phase::Landing | Phase::Dropping) {
                self.phase = Phase::Dropping;
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn finish_dropping_ok(&mut self, _tc: TestCase) {
            let asked = self.cards.finish_dropping_ok(&self.run);
            assert_eq!(asked, self.phase == Phase::Dropping);
            if self.phase != Phase::Landing {
                self.phase = Phase::Closed;
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn finish_dropping_err(&mut self, _tc: TestCase) {
            self.cards.finish_dropping_err(&self.run, "boom".into());
            if self.phase != Phase::Landing {
                self.phase = Phase::Preview;
            }
            self.check();
        }

        #[rule(weight = 1)]
        fn cancel(&mut self, _tc: TestCase) {
            self.cards.cancel(&self.run);
            self.phase = Phase::Closed;
            self.check();
        }
    }

    #[hegel::test(test_cases = 200)]
    fn landing_card_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(LandingCardModel::new())
            .steps(25)
            .run(tc);
    }

    #[test]
    fn late_preview_cannot_clobber_in_flight_land_or_drop() {
        let mut cards = LandingCards::default();
        let run = RunId("fork-1".into());

        // Start landing, then a late preview arrives: must stay Landing!
        cards.request_preview(&run);
        cards.start_landing(&run);
        cards.preview_arrived(&run, Ok(empty_landing()));
        assert_eq!(cards.get(&run), Some(&LandingState::Landing));
        assert!(cards.finish_landing_ok(&run));
        assert!(cards.entries.is_empty());

        // Start dropping, then a late preview or AskDrop arrives: must stay Dropping!
        cards.ask_drop(&run);
        cards.start_dropping(&run);
        cards.preview_arrived(&run, Err("stale".into()));
        cards.ask_drop(&run);
        assert_eq!(cards.get(&run), Some(&LandingState::Dropping));
        assert!(cards.finish_dropping_ok(&run));
        assert!(cards.entries.is_empty());
    }
}
