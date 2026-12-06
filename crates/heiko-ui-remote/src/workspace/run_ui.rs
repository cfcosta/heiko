//! Normalized per-run local UI presentation table ([`RunUiTable`]), replacing
//! nine parallel per-run maps/sets on [`super::Workspace`]:
//! `seen`, `run_models`, `pane_open`, `pane_seen`, `open_cards`,
//! `whole_cards`, `stretch_folds`, `folded`, and `asked`.
//!
//! Because all device-local presentation state for a run lives in one
//! [`RunUiState`] row, `replace_runs` prunes every field atomically with a
//! single `retain_live` call.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use heiko_agent::tool::RunId;

use crate::models::ModelChoice;

/// All device-local presentation state for a single run.
#[derive(Debug, Default)]
pub(crate) struct RunUiState {
    /// Replies of this run the user has seen (the rest are unread).
    pub(crate) seen: usize,
    /// Model override picked for this run's next message.
    pub(crate) model: Option<ModelChoice>,
    /// Whether this run's plugin pane is currently open.
    pub(crate) pane_open: bool,
    /// Latest freshness counter observed on this run's plugin pane.
    pub(crate) pane_seen: Option<u64>,
    /// Folded tool cards explicitly opened, by call id.
    pub(crate) open_cards: HashSet<String>,
    /// Tool cards expanded past their peek (`+ N more`), by call id.
    pub(crate) whole_cards: HashSet<String>,
    /// Explicit fold/unfold overrides for stretches of tool calls, by first
    /// call id.
    pub(crate) stretch_folds: HashMap<String, bool>,
    /// Whether this run's child rows are folded in the sidebar.
    pub(crate) folded: bool,
    /// When the current turn asked the model, for the live reasoning timer.
    pub(crate) asked: Option<Instant>,
}

/// Normalized per-run device-local UI state table.
#[derive(Debug, Default)]
pub(crate) struct RunUiTable {
    entries: HashMap<RunId, RunUiState>,
}

impl RunUiTable {
    pub(crate) fn get(&self, run: &RunId) -> Option<&RunUiState> {
        self.entries.get(run)
    }

    pub(crate) fn get_mut(&mut self, run: &RunId) -> Option<&mut RunUiState> {
        self.entries.get_mut(run)
    }

    pub(crate) fn entry(&mut self, run: &RunId) -> &mut RunUiState {
        self.entries.entry(run.clone()).or_default()
    }

    /// Prunes all presentation state for runs no longer in `live` in one step.
    pub(crate) fn retain_live(&mut self, live: &HashSet<&RunId>) {
        self.entries.retain(|id, _| live.contains(id));
    }

    pub(crate) fn seen(&self, run: &RunId) -> usize {
        self.get(run).map_or(0, |row| row.seen)
    }

    pub(crate) fn set_seen(&mut self, run: &RunId, count: usize) {
        self.entry(run).seen = count;
    }

    pub(crate) fn model(&self, run: &RunId) -> Option<ModelChoice> {
        self.get(run).and_then(|row| row.model.clone())
    }

    pub(crate) fn set_model(&mut self, run: &RunId, choice: ModelChoice) {
        self.entry(run).model = Some(choice);
    }

    pub(crate) fn take_model(&mut self, run: &RunId) -> Option<ModelChoice> {
        self.get_mut(run)?.model.take()
    }

    pub(crate) fn pane_is_open(&self, run: &RunId) -> bool {
        self.get(run).is_some_and(|row| row.pane_open)
    }

    pub(crate) fn open_pane(&mut self, run: &RunId) {
        self.entry(run).pane_open = true;
    }

    pub(crate) fn close_pane(&mut self, run: &RunId) {
        if let Some(row) = self.get_mut(run) {
            row.pane_open = false;
        }
    }

    pub(crate) fn toggle_pane(&mut self, run: &RunId) {
        let row = self.entry(run);
        row.pane_open = !row.pane_open;
    }

    /// Records the pane's current freshness counter and opens the pane if it
    /// grew strictly newer than what was previously observed.
    pub(crate) fn observe_pane_fresh(&mut self, run: &RunId, fresh: u64) {
        let row = self.entry(run);
        if row
            .pane_seen
            .replace(fresh)
            .is_some_and(|seen| fresh > seen)
        {
            row.pane_open = true;
        }
    }

    pub(crate) fn toggle_card(&mut self, run: &RunId, call_id: &str) {
        let cards = &mut self.entry(run).open_cards;
        if !cards.remove(call_id) {
            cards.insert(call_id.to_owned());
        }
    }

    pub(crate) fn card_open(&self, run: &RunId, call_id: &str) -> bool {
        self.get(run)
            .is_some_and(|row| row.open_cards.contains(call_id))
    }

    pub(crate) fn toggle_card_whole(&mut self, run: &RunId, call_id: &str) {
        let cards = &mut self.entry(run).whole_cards;
        if !cards.remove(call_id) {
            cards.insert(call_id.to_owned());
        }
    }

    pub(crate) fn card_whole(&self, run: &RunId, call_id: &str) -> bool {
        self.get(run)
            .is_some_and(|row| row.whole_cards.contains(call_id))
    }

    pub(crate) fn set_stretch_folded(
        &mut self,
        run: &RunId,
        first_call: &str,
        folded: bool,
    ) {
        self.entry(run)
            .stretch_folds
            .insert(first_call.to_owned(), folded);
    }

    pub(crate) fn stretch_folded(
        &self,
        run: &RunId,
        first_call: &str,
        default: bool,
    ) -> bool {
        self.get(run)
            .and_then(|row| row.stretch_folds.get(first_call))
            .copied()
            .unwrap_or(default)
    }

    pub(crate) fn is_folded(&self, run: &RunId) -> bool {
        self.get(run).is_some_and(|row| row.folded)
    }

    pub(crate) fn toggle_folded(&mut self, run: &RunId) {
        let row = self.entry(run);
        row.folded = !row.folded;
    }

    pub(crate) fn start_asked(&mut self, run: &RunId, now: Instant) {
        self.entry(run).asked = Some(now);
    }

    pub(crate) fn take_asked(&mut self, run: &RunId) -> Option<Instant> {
        self.get_mut(run)?.asked.take()
    }

    pub(crate) fn asked_elapsed(&self, run: &RunId) -> Option<Duration> {
        self.get(run)?.asked.map(|since| since.elapsed())
    }

    pub(crate) fn any_asked(&self) -> bool {
        self.entries.values().any(|row| row.asked.is_some())
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    struct RunUiModel {
        table: RunUiTable,
        runs: Vec<RunId>,
        seen: HashMap<RunId, usize>,
        pane_open: HashSet<RunId>,
        pane_seen: HashMap<RunId, u64>,
        open_cards: HashMap<RunId, HashSet<String>>,
        folded: HashSet<RunId>,
        asked: HashSet<RunId>,
    }

    impl RunUiModel {
        fn new() -> Self {
            Self {
                table: RunUiTable::default(),
                runs: (0..3)
                    .map(|i| RunId(format!("run-{i}").into()))
                    .collect(),
                seen: HashMap::new(),
                pane_open: HashSet::new(),
                pane_seen: HashMap::new(),
                open_cards: HashMap::new(),
                folded: HashSet::new(),
                asked: HashSet::new(),
            }
        }

        fn draw_run(&self, tc: &TestCase) -> RunId {
            let idx =
                tc.draw(gs::integers::<usize>().max_value(self.runs.len() - 1));
            self.runs[idx].clone()
        }

        fn check(&self) {
            for run in &self.runs {
                assert_eq!(
                    self.table.seen(run),
                    self.seen.get(run).copied().unwrap_or(0)
                );
                assert_eq!(
                    self.table.pane_is_open(run),
                    self.pane_open.contains(run)
                );
                assert_eq!(
                    self.table.is_folded(run),
                    self.folded.contains(run)
                );
                assert_eq!(
                    self.table.asked_elapsed(run).is_some(),
                    self.asked.contains(run)
                );
                for call in ["c0", "c1"] {
                    assert_eq!(
                        self.table.card_open(run, call),
                        self.open_cards
                            .get(run)
                            .is_some_and(|s| s.contains(call))
                    );
                }
            }
            assert_eq!(self.table.any_asked(), !self.asked.is_empty());
        }
    }

    #[hegel::state_machine]
    impl RunUiModel {
        #[rule(weight = 3)]
        fn set_seen(&mut self, tc: TestCase) {
            let run = self.draw_run(&tc);
            let n = tc.draw(gs::integers::<usize>().max_value(20));
            self.table.set_seen(&run, n);
            self.seen.insert(run, n);
            self.check();
        }

        #[rule(weight = 3)]
        fn observe_pane(&mut self, tc: TestCase) {
            let run = self.draw_run(&tc);
            let fresh = tc.draw(gs::integers::<u64>().max_value(5));
            self.table.observe_pane_fresh(&run, fresh);
            if self
                .pane_seen
                .insert(run.clone(), fresh)
                .is_some_and(|prev| fresh > prev)
            {
                self.pane_open.insert(run);
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn toggle_pane(&mut self, tc: TestCase) {
            let run = self.draw_run(&tc);
            self.table.toggle_pane(&run);
            if !self.pane_open.remove(&run) {
                self.pane_open.insert(run);
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn toggle_card(&mut self, tc: TestCase) {
            let run = self.draw_run(&tc);
            let call = if tc.draw(gs::booleans()) { "c0" } else { "c1" };
            self.table.toggle_card(&run, call);
            let set = self.open_cards.entry(run).or_default();
            if !set.remove(call) {
                set.insert(call.to_owned());
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn toggle_folded(&mut self, tc: TestCase) {
            let run = self.draw_run(&tc);
            self.table.toggle_folded(&run);
            if !self.folded.remove(&run) {
                self.folded.insert(run);
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn toggle_asked(&mut self, tc: TestCase) {
            let run = self.draw_run(&tc);
            if tc.draw(gs::booleans()) {
                self.table.start_asked(&run, Instant::now());
                self.asked.insert(run);
            } else {
                let got = self.table.take_asked(&run);
                assert_eq!(got.is_some(), self.asked.remove(&run));
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn retain_subset(&mut self, tc: TestCase) {
            let keep: Vec<RunId> = self
                .runs
                .iter()
                .filter(|_| tc.draw(gs::booleans()))
                .cloned()
                .collect();
            let live: HashSet<&RunId> = keep.iter().collect();
            self.table.retain_live(&live);
            self.seen.retain(|id, _| live.contains(id));
            self.pane_open.retain(|id| live.contains(id));
            self.pane_seen.retain(|id, _| live.contains(id));
            self.open_cards.retain(|id, _| live.contains(id));
            self.folded.retain(|id| live.contains(id));
            self.asked.retain(|id| live.contains(id));
            self.check();
            // No non-live entry may remain in the normalized table.
            assert!(self.table.entries.keys().all(|id| live.contains(id)));
        }
    }

    #[hegel::test(test_cases = 200)]
    fn run_ui_table_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(RunUiModel::new())
            .steps(25)
            .run(tc);
    }
}
