//! Per-run UI turn-flow `statig` state machine ([`RunFlow`]) and normalized
//! table ([`RunFlows`]), replacing parallel `queued` and `resuming` side maps
//! on [`super::Workspace`].
//!
//! States:
//! - `Idle`: the run is neither resuming nor holding queued steering messages.
//! - `Resuming { prev, queued }`: a finished run was asked to resume; `prev`
//!   is its prior [`RunStatus`] for rollback if resuming fails, and `queued`
//!   holds any steering messages typed before `RunStart` arrives.
//! - `Live { queued }`: the run is live and has non-empty queued steering
//!   messages waiting to be read.

use std::collections::HashMap;

use heiko_agent::tool::RunId;
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use crate::view::RunStatus;

enum FlowInput<'a> {
    Resume(RunStatus),
    RunStart,
    Steer(String),
    Steered(&'a str),
    RunEnd,
    ResumeFailed,
}

#[derive(Default)]
struct Flow;

#[state_machine(initial = "State::idle()")]
impl Flow {
    #[state]
    fn idle(event: &FlowInput<'_>) -> Outcome<State> {
        match event {
            FlowInput::Resume(prev) => {
                Transition(State::resuming(prev.clone(), Vec::new()))
            }
            FlowInput::Steer(text) => {
                Transition(State::live(vec![text.clone()]))
            }
            FlowInput::RunStart
            | FlowInput::Steered(_)
            | FlowInput::RunEnd
            | FlowInput::ResumeFailed => Handled,
        }
    }

    #[state]
    fn resuming(
        prev: &mut RunStatus,
        queued: &mut Vec<String>,
        event: &FlowInput<'_>,
    ) -> Outcome<State> {
        match event {
            FlowInput::Resume(next_prev) => {
                *prev = next_prev.clone();
                Handled
            }
            FlowInput::RunStart => {
                if queued.is_empty() {
                    Transition(State::idle())
                } else {
                    let carried = std::mem::take(queued);
                    Transition(State::live(carried))
                }
            }
            FlowInput::Steer(text) => {
                queued.push(text.clone());
                Handled
            }
            FlowInput::Steered(text) => {
                if let Some(at) = queued.iter().position(|q| q == text) {
                    queued.remove(at);
                }
                Handled
            }
            FlowInput::RunEnd | FlowInput::ResumeFailed => {
                Transition(State::idle())
            }
        }
    }

    #[state]
    fn live(
        queued: &mut Vec<String>,
        event: &FlowInput<'_>,
    ) -> Outcome<State> {
        match event {
            FlowInput::Resume(prev) => {
                Transition(State::resuming(prev.clone(), Vec::new()))
            }
            FlowInput::Steer(text) => {
                queued.push(text.clone());
                Handled
            }
            FlowInput::Steered(text) => {
                if let Some(at) = queued.iter().position(|q| q == text) {
                    queued.remove(at);
                }
                if queued.is_empty() {
                    Transition(State::idle())
                } else {
                    Handled
                }
            }
            FlowInput::RunEnd => Transition(State::idle()),
            FlowInput::RunStart | FlowInput::ResumeFailed => Handled,
        }
    }
}

/// Per-run turn-flow state machine.
pub(super) struct RunFlow(StateMachine<Flow>);

impl Default for RunFlow {
    fn default() -> Self {
        Self(Flow.state_machine())
    }
}

impl RunFlow {
    fn is_idle(&self) -> bool {
        matches!(self.0.state(), State::Idle {})
    }

    pub(super) fn start_resuming(&mut self, prev: RunStatus) {
        self.0.handle(&FlowInput::Resume(prev));
    }

    pub(super) fn run_started(&mut self) {
        self.0.handle(&FlowInput::RunStart);
    }

    pub(super) fn steer(&mut self, text: String) {
        self.0.handle(&FlowInput::Steer(text));
    }

    pub(super) fn steered(&mut self, text: &str) {
        self.0.handle(&FlowInput::Steered(text));
    }

    pub(super) fn run_ended(&mut self) {
        self.0.handle(&FlowInput::RunEnd);
    }

    pub(super) fn resume_failed(&mut self) -> Option<RunStatus> {
        let prev = self.resuming_status().cloned();
        self.0.handle(&FlowInput::ResumeFailed);
        prev
    }

    pub(super) fn queued(&self) -> Option<&[String]> {
        match self.0.state() {
            State::Resuming { queued, .. } | State::Live { queued }
                if !queued.is_empty() =>
            {
                Some(queued.as_slice())
            }
            _ => None,
        }
    }

    pub(super) fn resuming_status(&self) -> Option<&RunStatus> {
        match self.0.state() {
            State::Resuming { prev, .. } => Some(prev),
            _ => None,
        }
    }
}

/// Normalized per-run table of [`RunFlow`] state machines.
///
/// Entries are pruned automatically whenever a run returns to `Idle`.
#[derive(Default)]
pub(crate) struct RunFlows {
    entries: HashMap<RunId, RunFlow>,
}

impl RunFlows {
    pub(crate) fn start_resuming(&mut self, run: RunId, prev: RunStatus) {
        self.entries.entry(run).or_default().start_resuming(prev);
    }

    pub(crate) fn run_started(&mut self, run: &RunId) {
        if let Some(flow) = self.entries.get_mut(run) {
            flow.run_started();
            if flow.is_idle() {
                self.entries.remove(run);
            }
        }
    }

    pub(crate) fn steer(&mut self, run: RunId, text: String) {
        self.entries.entry(run).or_default().steer(text);
    }

    pub(crate) fn steered(&mut self, run: &RunId, text: &str) {
        if let Some(flow) = self.entries.get_mut(run) {
            flow.steered(text);
            if flow.is_idle() {
                self.entries.remove(run);
            }
        }
    }

    pub(crate) fn run_ended(&mut self, run: &RunId) {
        if let Some(flow) = self.entries.get_mut(run) {
            flow.run_ended();
            if flow.is_idle() {
                self.entries.remove(run);
            }
        }
    }

    pub(crate) fn resume_failed(&mut self, run: &RunId) -> Option<RunStatus> {
        let flow = self.entries.get_mut(run)?;
        let prev = flow.resume_failed();
        if flow.is_idle() {
            self.entries.remove(run);
        }
        prev
    }

    pub(crate) fn queued(&self, run: &RunId) -> Option<&[String]> {
        self.entries.get(run).and_then(RunFlow::queued)
    }

    /// Projects back to the wire-compatible `(queued, resuming)` maps for
    /// [`super::Synced`].
    pub(crate) fn to_synced_maps(
        &self,
    ) -> (HashMap<RunId, Vec<String>>, HashMap<RunId, RunStatus>) {
        let mut queued = HashMap::new();
        let mut resuming = HashMap::new();
        for (run, flow) in &self.entries {
            if let Some(items) = flow.queued() {
                queued.insert(run.clone(), items.to_vec());
            }
            if let Some(prev) = flow.resuming_status() {
                resuming.insert(run.clone(), prev.clone());
            }
        }
        (queued, resuming)
    }

    /// Rebuilds the normalized flow table from a [`super::Synced`] snapshot.
    pub(crate) fn from_synced_maps(
        queued: HashMap<RunId, Vec<String>>,
        resuming: HashMap<RunId, RunStatus>,
    ) -> Self {
        let mut flows = Self::default();
        for (run, prev) in resuming {
            flows.start_resuming(run, prev);
        }
        for (run, texts) in queued {
            for text in texts {
                flows.steer(run.clone(), text);
            }
        }
        flows
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_agent::event::StopReason;

    use super::*;

    fn draw_status(tc: &TestCase) -> RunStatus {
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => RunStatus::Finished(StopReason::Stop),
            1 => RunStatus::Finished(StopReason::Cancelled),
            _ => RunStatus::Interrupted,
        }
    }

    struct FlowModel {
        flows: RunFlows,
        run: RunId,
        resuming: Option<RunStatus>,
        queued: Vec<String>,
    }

    impl FlowModel {
        fn new() -> Self {
            Self {
                flows: RunFlows::default(),
                run: RunId("run-1".into()),
                resuming: None,
                queued: Vec::new(),
            }
        }

        fn check(&self) {
            let actual_queued = self.flows.queued(&self.run);
            if self.queued.is_empty() {
                assert_eq!(actual_queued, None);
            } else {
                assert_eq!(actual_queued, Some(self.queued.as_slice()));
            }

            let (q_map, r_map) = self.flows.to_synced_maps();
            if self.queued.is_empty() {
                assert!(!q_map.contains_key(&self.run));
            } else {
                assert_eq!(q_map.get(&self.run), Some(&self.queued));
            }
            assert_eq!(r_map.get(&self.run), self.resuming.as_ref());

            // Idle entries must be pruned from the table.
            if self.queued.is_empty() && self.resuming.is_none() {
                assert!(self.flows.entries.is_empty());
            }

            // Round-trip through Synced maps preserves exact state.
            let rebuilt = RunFlows::from_synced_maps(q_map.clone(), r_map.clone());
            assert_eq!(rebuilt.to_synced_maps(), (q_map, r_map));
        }
    }

    #[hegel::state_machine]
    impl FlowModel {
        #[rule(weight = 3)]
        fn resume(&mut self, tc: TestCase) {
            let prev = draw_status(&tc);
            self.flows.start_resuming(self.run.clone(), prev.clone());
            if self.resuming.is_none() {
                self.queued.clear();
            }
            self.resuming = Some(prev);
            self.check();
        }

        #[rule(weight = 3)]
        fn run_start(&mut self, _tc: TestCase) {
            self.flows.run_started(&self.run);
            self.resuming = None;
            self.check();
        }

        #[rule(weight = 4)]
        fn steer(&mut self, tc: TestCase) {
            let n = tc.draw(gs::integers::<u8>().max_value(4));
            let text = format!("msg-{n}");
            self.flows.steer(self.run.clone(), text.clone());
            self.queued.push(text);
            self.check();
        }

        #[rule(weight = 3)]
        fn steered(&mut self, tc: TestCase) {
            let n = tc.draw(gs::integers::<u8>().max_value(4));
            let text = format!("msg-{n}");
            self.flows.steered(&self.run, &text);
            if let Some(at) = self.queued.iter().position(|q| q == &text) {
                self.queued.remove(at);
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn run_end(&mut self, _tc: TestCase) {
            self.flows.run_ended(&self.run);
            self.resuming = None;
            self.queued.clear();
            self.check();
        }

        #[rule(weight = 2)]
        fn resume_failed(&mut self, _tc: TestCase) {
            let got = self.flows.resume_failed(&self.run);
            let expected = self.resuming.take();
            assert_eq!(got, expected);
            if expected.is_some() {
                self.queued.clear();
            }
            self.check();
        }
    }

    #[hegel::test(test_cases = 200)]
    fn run_flow_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(FlowModel::new())
            .steps(25)
            .run(tc);
    }

    #[test]
    fn resume_steer_start_and_fail_edge_cases() {
        let mut flows = RunFlows::default();
        let run = RunId("r1".into());

        // Steer typed while resuming survives RunStart, then drains on Steered.
        flows.start_resuming(run.clone(), RunStatus::Finished(StopReason::Stop));
        flows.steer(run.clone(), "first".into());
        flows.steer(run.clone(), "second".into());
        flows.run_started(&run);
        assert_eq!(
            flows.queued(&run),
            Some(["first".to_owned(), "second".to_owned()].as_slice())
        );
        flows.steered(&run, "first");
        assert_eq!(flows.queued(&run), Some(["second".to_owned()].as_slice()));
        flows.run_ended(&run);
        assert_eq!(flows.queued(&run), None);
        assert!(flows.entries.is_empty());

        // ResumeFailed rolls back status AND clears any queued steers.
        flows.start_resuming(run.clone(), RunStatus::Interrupted);
        flows.steer(run.clone(), "stale".into());
        assert_eq!(flows.resume_failed(&run), Some(RunStatus::Interrupted));
        assert_eq!(flows.queued(&run), None);
        assert!(flows.entries.is_empty());
    }
}
