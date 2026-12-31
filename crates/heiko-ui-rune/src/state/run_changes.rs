//! What the runs on show changed in their repositories (ADR 0093). The host
//! reads a repository for it, so it is asked once, and again only when the
//! run did something since.

use std::{collections::HashMap, sync::Arc};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::vcs::RunChange;
use heiko_ui_state::view::{Item, RunView};

/// `None` in an answer is a run that changed nothing.
pub(crate) type Answer = Arc<Result<Option<RunChange>, String>>;

/// Moves whenever the run may have changed its files.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    live: bool,
    revision: Option<String>,
    finished_calls: usize,
}

impl Mark {
    fn of(run: &RunView) -> Self {
        let finished = |item: &&Item| matches!(item, Item::Tool(card) if card.data.result.is_some());
        Self {
            live: run.status.is_live(),
            revision: run.revision.clone(),
            finished_calls: run.items.iter().filter(finished).count(),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Asked {
    mark: Option<Mark>,
    waiting: bool,
    answer: Option<Answer>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RunChanges(HashMap<RunId, Asked>);

impl RunChanges {
    /// Whether the host must be asked about `run` now. One question is
    /// under way at a time: a busy run is asked about again after it.
    pub(crate) fn ask(&mut self, run: &RunView) -> bool {
        if run.checkout.is_none() {
            return false;
        }
        let asked = self.0.entry(run.id.clone()).or_default();
        let mark = Some(Mark::of(run));
        if asked.waiting || asked.mark == mark {
            return false;
        }
        asked.mark = mark;
        asked.waiting = true;
        true
    }

    /// The last answer stays on show while a newer one is on its way.
    pub(crate) fn answer(
        &mut self,
        run: &RunId,
        change: Result<Option<RunChange>, String>,
    ) {
        let asked = self.0.entry(run.clone()).or_default();
        asked.waiting = false;
        asked.answer = Some(Arc::new(change));
    }

    pub(crate) fn get(&self, run: &RunId) -> Option<&Answer> {
        self.0.get(run)?.answer.as_ref()
    }

    /// There is something to show: a change, or why it cannot be read.
    pub(crate) fn shows(&self, run: &RunId) -> bool {
        self.get(run)
            .is_some_and(|answer| !matches!(**answer, Ok(None)))
    }

    pub(crate) fn retain(&mut self, exists: impl Fn(&RunId) -> bool) {
        self.0.retain(|run, _| exists(run));
    }

    /// The host is a new connection: what it was asked is lost.
    pub(crate) fn ask_again(&mut self) {
        for asked in self.0.values_mut() {
            asked.mark = None;
            asked.waiting = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::RepoId;

    use super::*;

    fn run() -> RunView {
        RunView::new(RunId("a".into()), "a", "coder", "test")
            .with_checkout(RepoId("api".into()))
    }

    #[test]
    fn a_run_is_asked_about_once_until_it_moves() {
        let mut changes = RunChanges::default();
        let mut run = run();
        assert!(changes.ask(&run));
        assert!(!changes.ask(&run));
        changes.answer(&run.id, Ok(None));
        assert!(!changes.ask(&run));
        assert!(!changes.shows(&run.id));
        run.revision = Some("new".into());
        assert!(changes.ask(&run));
        changes.answer(&run.id, Err("no repository".into()));
        assert!(changes.shows(&run.id));
    }

    #[test]
    fn a_run_with_no_checkout_is_never_asked_about() {
        let run = RunView::new(RunId("a".into()), "a", "coder", "test");
        assert!(!RunChanges::default().ask(&run));
    }

    /// Whatever the order of moves, answers and lost connections: one
    /// question at a time, and a quiet run ends with an answer about the
    /// state it is in.
    #[hegel::test]
    fn the_last_answer_is_about_the_last_state(tc: TestCase) {
        let mut changes = RunChanges::default();
        let mut run = run();
        let mut open: Option<Option<String>> = None;
        let mut answered = None;
        for step in tc.draw(gs::vecs(gs::integers::<u8>()).max_size(40)) {
            match step % 4 {
                0 => run.revision = Some(step.to_string()),
                1 => {
                    changes.ask_again();
                    open = None;
                }
                2 => {
                    if let Some(about) = open.take() {
                        changes.answer(&run.id, Ok(None));
                        answered = Some(about);
                    }
                }
                _ => {}
            }
            if changes.ask(&run) {
                assert!(open.is_none(), "two questions at once");
                open = Some(run.revision.clone());
            }
        }
        while let Some(about) = open.take() {
            changes.answer(&run.id, Ok(None));
            answered = Some(about);
            if changes.ask(&run) {
                open = Some(run.revision.clone());
            }
        }
        if let Some(about) = answered {
            assert_eq!(about, run.revision);
        }
    }
}
