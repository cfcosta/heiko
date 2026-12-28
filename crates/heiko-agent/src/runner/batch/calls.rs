//! Each live caller has one FIFO. A sequential call runs alone and
//! prevents later parallel calls from overtaking it. Removing the caller
//! consumes its queue. Running calls keep their own cancellation tokens.

use std::collections::VecDeque;

use crate::tool::ExecutionMode;

enum Active {
    Shared(usize),
    Exclusive,
}

pub(super) struct Calls<T> {
    active: Active,
    waiting: VecDeque<(ExecutionMode, T)>,
}

impl<T> Default for Calls<T> {
    fn default() -> Self {
        Self {
            active: Active::Shared(0),
            waiting: VecDeque::new(),
        }
    }
}

impl<T> Calls<T> {
    pub(super) fn queue(&mut self, call: T, mode: ExecutionMode) {
        self.waiting.push_back((mode, call));
    }

    pub(super) fn start(&mut self) -> Vec<T> {
        let mut starting = Vec::new();
        while let Active::Shared(count) = self.active
            && let Some((mode, call)) =
                self.waiting.pop_front_if(|(mode, _)| {
                    count == 0 || *mode == ExecutionMode::Parallel
                })
        {
            self.active = match mode {
                ExecutionMode::Sequential => Active::Exclusive,
                ExecutionMode::Parallel => Active::Shared(count + 1),
            };
            starting.push(call);
        }
        starting
    }

    pub(super) fn returned(&mut self) {
        self.active = match self.active {
            Active::Shared(count) => Active::Shared(count - 1),
            Active::Exclusive => Active::Shared(0),
        }
    }

    pub(super) fn into_waiting(self) -> impl Iterator<Item = T> {
        self.waiting.into_iter().map(|(_, call)| call)
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    /// Compare arbitrary arrivals, completions and cancellation with a
    /// list of the calls currently occupying the scope.
    #[hegel::test(test_cases = 300)]
    fn a_scope_runs_its_calls_as_their_tools_allow(tc: TestCase) {
        let mut calls = Calls::default();
        let mut waiting = VecDeque::new();
        let mut running = Vec::new();
        let actions =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(5)).max_size(80));
        for (id, action) in actions.into_iter().enumerate() {
            match action {
                0..=2 => {
                    let mode = if action == 0 {
                        ExecutionMode::Sequential
                    } else {
                        ExecutionMode::Parallel
                    };
                    waiting.push_back((id, mode));
                    calls.queue(id, mode);
                }
                3 if !running.is_empty() => {
                    running.pop();
                    calls.returned();
                }
                _ => {}
            }
            let mut expected = Vec::new();
            while let Some(&(id, mode)) = waiting.front() {
                if !running.is_empty()
                    && (running.contains(&ExecutionMode::Sequential)
                        || mode == ExecutionMode::Sequential)
                {
                    break;
                }
                waiting.pop_front();
                running.push(mode);
                expected.push(id);
            }
            assert_eq!(calls.start(), expected);
        }
        assert!(
            calls
                .into_waiting()
                .eq(waiting.into_iter().map(|(id, _)| id))
        );
    }
}
