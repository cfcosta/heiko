//! Landing a fork or a sub-agent's work on its parent, or dropping it.

use super::*;
use crate::{
    inbox::{Answer, Rank},
    queue::{MainConflicts, Waiting},
};

impl Workspace {
    /// Asks what landing `run` on its parent would do (ADR 0014).
    pub fn preview_landing(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.landings.request_preview(run);
        cx.emit(WorkspaceEvent::PreviewLanding { run: run.clone() });
        cx.notify();
    }

    /// heiko starts `run`'s next turn itself with `prompt`: resolving what a
    /// landing left in conflict (ADR 0014). It shows as heiko's.
    pub fn heiko_turn(
        &mut self,
        run: &RunId,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        self.heiko_starts(run, Some(prompt), cx);
    }

    /// heiko starts `run`'s next turn itself, with `prompt` shown as
    /// heiko's message, or with none shown.
    fn heiko_starts(
        &mut self,
        run: &RunId,
        prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.replica().heiko_starts(run, prompt) {
            self.bump_runs_shape();
            cx.notify();
        }
    }

    /// The work a call of `run` left going ended
    /// ([`HostUpdate::CallEnded`]): the call's row says the end, and
    /// heiko's word of it to the run shows nowhere. `turn`: heiko woke
    /// the run with it, a turn of its own.
    pub fn call_ended(
        &mut self,
        run: &RunId,
        ended: &heiko_ui_plugin::LaterEnd,
        text: Option<String>,
        turn: bool,
        cx: &mut Context<Self>,
    ) {
        if self.replica().call_ended(run, ended, text, turn) {
            self.bump_runs_shape();
        }
        cx.notify();
    }

    pub fn set_landing_preview(
        &mut self,
        run: &RunId,
        preview: Result<Landing, String>,
        cx: &mut Context<Self>,
    ) {
        self.landings.preview_arrived(run, preview);
        cx.notify();
    }

    /// Puts a landing preview away without landing.
    pub fn cancel_landing(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.landings.cancel(run);
        cx.notify();
    }

    /// Lands `run` on its parent.
    pub fn land(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.answering_run(run, |_| Some(Answer::Landed), cx);
        self.landings.start_landing(run);
        cx.emit(WorkspaceEvent::Land { run: run.clone() });
        cx.notify();
    }

    /// What landing `run` came to. Landed, the parent's chat gets a card
    /// for it, the child's chat closes, and the parent opens when the
    /// person was waiting on this landing.
    pub fn landed(
        &mut self,
        run: &RunId,
        landing: Result<Landing, String>,
        cx: &mut Context<Self>,
    ) {
        let landing = match landing {
            Ok(landing) => landing,
            Err(error) => {
                self.forget_answer_of(run);
                if !self.replica().landed_err(run, error.clone()) {
                    self.landings.finish_landing_err(run, error);
                }
                cx.notify();
                return;
            }
        };
        // The person who just asked for it follows it to its parent; a
        // chat that waited in the queue lands while they are elsewhere.
        let asked = self.landings.finish_landing_ok(run);
        let Some((parent, close_run)) = self.replica().landed_ok(run, landing)
        else {
            return;
        };
        self.bump_runs_shape();
        if let Some(ev) = close_run {
            self.sync_next_model();
            cx.emit(ev);
        }
        // Asked for from the inbox, the inbox stays.
        if asked && !matches!(self.route, Route::Inbox { .. }) {
            match parent {
                Some(parent) => self.navigate(Route::Run(parent), cx),
                None => self.navigate(Route::inbox(), cx),
            }
        } else {
            cx.notify();
        }
    }

    /// A landing heiko finished as it started, after closing in its
    /// middle: the parent's chat gets its card, unless history brought
    /// it already, and the child is closed, landed. Nothing opens.
    pub fn landing_finished(
        &mut self,
        record: LandingRecord,
        cx: &mut Context<Self>,
    ) {
        if let Some(ev) = self.replica().landing_finished(record) {
            self.sync_next_model();
            cx.emit(ev);
        }
        self.bump_runs_shape();
        cx.notify();
    }

    /// `record`'s chat landed by itself and went on (ADR 0034): the card
    /// goes in its parent's chat, in place of the fork waiting there,
    /// and in its own. Nothing closes.
    pub fn landed_itself(
        &mut self,
        record: LandingRecord,
        cx: &mut Context<Self>,
    ) {
        self.replica().landed_itself(record);
        cx.notify();
    }

    /// Asks before dropping `run`, a child run.
    pub fn ask_drop(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.landings.ask_drop(run);
        cx.notify();
    }

    /// Drops `run`: its own changes are abandoned, and it closes.
    pub fn drop_child(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.answering_run(
            run,
            |_| Some(Answer::Said("You dropped it".into())),
            cx,
        );
        self.landings.start_dropping(run);
        cx.emit(WorkspaceEvent::DropChild { run: run.clone() });
        cx.notify();
    }

    /// What dropping `run` came to. Dropped, its chat closes and its
    /// parent opens.
    pub fn dropped(
        &mut self,
        run: &RunId,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = result {
            self.landings.finish_dropping_err(run, error);
            cx.notify();
            return;
        }
        let asked = self.landings.finish_dropping_ok(run);
        let (parent, close_run) = self.replica().dropped_ok(run);
        self.bump_runs_shape();
        if let Some(ev) = close_run {
            self.sync_next_model();
            cx.emit(ev);
        }
        // Asked for from the inbox, the inbox stays.
        let from_inbox = matches!(self.route, Route::Inbox { .. });
        if let Some(parent) = parent.filter(|_| {
            (asked && !from_inbox) || self.route == Route::Run(run.clone())
        }) {
            self.navigate(Route::Run(parent), cx);
        } else {
            cx.notify();
        }
    }

    /// Goes on with `run`, which heiko closing cut off: the host shows
    /// heiko's message saying so, and resumes it in its workspace.
    pub fn resume_cut_off(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.answering_run(
            run,
            |_| Some(Answer::Said("You continued it".into())),
            cx,
        );
        self.follow = true;
        cx.emit(WorkspaceEvent::ResumeCutOff { run: run.clone() });
        cx.notify();
    }

    /// What the host says of `main`'s landing queue and the conflicts
    /// on its stack. A chat that joined the queue is no longer landing:
    /// its card says where it waits.
    pub fn set_landing_queue(
        &mut self,
        main: &RunId,
        queue: Vec<Waiting>,
        conflicts: Option<MainConflicts>,
        cx: &mut Context<Self>,
    ) {
        for waiting in &queue {
            self.landings.cancel(&RunId(waiting.run.as_str().into()));
        }
        self.replica().set_landing_queue(main, queue, conflicts);
        cx.notify();
    }

    /// Where `run` waits to land, if it does: its place in its parent's
    /// queue, from 1, and what the host last found of it.
    pub fn queued(&self, run: &RunId) -> Option<(usize, &Waiting)> {
        let parent = self.run(run)?.origin.parent()?;
        self.run(parent)?
            .landing_queue
            .iter()
            .enumerate()
            .find(|(_, waiting)| *waiting.run == *run.0)
            .map(|(at, waiting)| (at + 1, waiting))
    }

    /// Takes `run` out of its parent's landing queue.
    pub fn unqueue(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.answering_run(
            run,
            |rank| {
                (rank == Rank::Ask).then(|| {
                    Answer::Said("You took it out of the queue".into())
                })
            },
            cx,
        );
        cx.emit(WorkspaceEvent::Unqueue { run: run.clone() });
        cx.notify();
    }

    /// Starts heiko's resolving turn on `main` again.
    pub fn resolve_again(&mut self, main: &RunId, cx: &mut Context<Self>) {
        self.answering_run(
            main,
            |_| Some(Answer::Said("You asked heiko to resolve it".into())),
            cx,
        );
        self.follow = true;
        cx.emit(WorkspaceEvent::ResolveAgain { main: main.clone() });
        cx.notify();
    }

    /// The person will resolve `main`'s conflicts themselves: the card
    /// goes; main stays marked until it is clean.
    pub fn dismiss_conflicts(&mut self, main: &RunId, cx: &mut Context<Self>) {
        self.answering_run(
            main,
            |_| Some(Answer::Said("You will resolve it yourself".into())),
            cx,
        );
        if let Some(conflicts) = self
            .runs
            .iter_mut()
            .find(|view| &view.id == main)
            .and_then(|view| view.main_conflicts.as_mut())
        {
            conflicts.dismissed = true;
        }
        cx.emit(WorkspaceEvent::DismissConflicts { main: main.clone() });
        self.settle_inbox(cx);
        cx.notify();
    }

    pub fn landing(&self, run: &RunId) -> Option<&LandingState> {
        self.landings.get(run)
    }

    pub fn keep_branch(&mut self, run: &RunId, cx: &mut Context<Self>) {
        // It shows once the host keeps it (`HostUpdate::BranchKept`).
        cx.emit(WorkspaceEvent::KeepBranch { run: run.clone() });
        cx.notify();
    }
}
