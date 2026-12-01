//! Turn forking, sheet/events toggles, and transcript follow state.

use gpui::{Context, Focusable as _, Window};
use heiko_agent::tool::RunId;

use super::Workspace;
use crate::{route::Route, view::RunView};

/// How many replies `run` has: its texts from the model.
pub(super) fn replies(run: &RunView) -> usize {
    run.items
        .iter()
        .filter(|item| matches!(item, crate::view::Item::Text(_)))
        .count()
}

/// `run`'s transcript up to the end of `turn`, for a fork after it.
pub(super) fn inherited_items(
    run: &RunView,
    turn: u32,
) -> Vec<crate::view::Item> {
    let end = run.items.iter().position(|item| {
        matches!(item, crate::view::Item::TurnEnd { turn: t } if *t == turn)
    });
    end.map_or_else(Vec::new, |end| run.items[..=end].to_vec())
}

impl Workspace {
    /// The last turn of `run` that can be forked from: its last finished
    /// turn.
    pub(super) fn last_fork_turn(run: &RunView) -> u32 {
        if run.status.is_live() {
            run.turn.saturating_sub(1)
        } else {
            run.turn
        }
    }

    /// The last turn of `run` a new chat can start from: its last
    /// finished turn.
    pub fn last_fork_turn_of(run: &RunView) -> u32 {
        Self::last_fork_turn(run)
    }

    /// Whether `run` can be forked at all. Runs nest one level (ADR
    /// 0016): a repository's main chat has chats under it, and those,
    /// like sub-agents, have nothing under them.
    pub fn can_fork(&self, run: &RunView) -> bool {
        self.is_main(&run.id)
    }

    /// Whether a fork can start after `turn` of `run`: the run can be
    /// forked, and the turn has ended.
    pub fn can_fork_at(&self, run: &RunView, turn: u32) -> bool {
        self.can_fork(run) && turn >= 1 && turn <= Self::last_fork_turn(run)
    }

    /// Puts the composer in fork mode: the next message starts a fork of
    /// the current run, after its latest finished turn.
    pub fn start_fork(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.current() else { return };
        let (id, turn) = (run.id.clone(), Self::last_fork_turn(run).max(1));
        self.fork_from(&id, turn, window, cx);
    }

    /// Puts the composer in fork mode for a fork of `run` after `turn`,
    /// as the transcript's "Fork from here" does.
    pub fn fork_from(
        &mut self,
        run: &RunId,
        turn: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.start_fork_at(run, turn, cx) {
            self.composer.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// Fork mode for `run` after `turn`, on the run's model, without
    /// moving the keyboard focus. Returns whether it started.
    pub fn start_fork_at(
        &mut self,
        run: &RunId,
        turn: u32,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(run) = self.run(run).filter(|run| self.can_fork(run)) else {
            return false;
        };
        let (id, turn) = (
            run.id.clone(),
            turn.clamp(1, Self::last_fork_turn(run).max(1)),
        );
        let model = self.default_of(run);
        // The fork is written on a run's screen: the one open, else
        // the run's own.
        if !matches!(self.route, Route::Run(_)) {
            self.navigate(Route::Run(id.clone()), cx);
        }
        self.fork_model = model;
        self.forking = Some((id, turn));
        self.sheet_open = false;
        self.sync_composer_draft(cx);
        self.composer.update(cx, |input, _| {
            input.set_placeholder("What should the fork try instead?");
        });
        cx.notify();
        true
    }

    /// Moves the fork point one turn back or forward.
    pub(super) fn step_fork(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some((run, turn)) = self.forking.clone() else {
            return;
        };
        let last = self.run(&run).map_or(1, Self::last_fork_turn).max(1);
        let turn = turn.saturating_add_signed(delta).clamp(1, last);
        self.forking = Some((run, turn));
        self.sync_composer_draft(cx);
        cx.notify();
    }

    pub(super) fn cancel_fork(&mut self, cx: &mut Context<Self>) {
        self.forking = None;
        self.sync_composer_draft(cx);
        self.sync_placeholder(cx);
        cx.notify();
    }

    pub fn sheet_is_open(&self) -> bool {
        self.sheet_open
    }

    pub fn toggle_sheet(&mut self, cx: &mut Context<Self>) {
        self.sheet_open = !self.sheet_open;
        cx.notify();
    }

    /// Opens or closes the side panel's event log.
    pub fn toggle_events(&mut self, cx: &mut Context<Self>) {
        self.events_open = !self.events_open;
        cx.notify();
    }

    pub fn events_open(&self) -> bool {
        self.events_open
    }

    /// Submits `text` as if typed into the composer: it steers the open
    /// run if one is live, or starts a new run.
    /// What the composer holds.
    /// Whether the transcript keeps to its newest output; scrolling up
    /// stops it.
    pub fn follows(&self) -> bool {
        self.follow
    }
}
