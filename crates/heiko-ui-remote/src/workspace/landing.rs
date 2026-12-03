//! Landing a fork or a sub-agent's work on its parent, or dropping it.

use super::*;
use crate::{
    inbox::{Answer, Rank},
    queue::{MainConflicts, Waiting},
};

impl Workspace {
    /// Asks what landing `run` on its parent would do (ADR 0014).
    pub fn preview_landing(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.landings.insert(run.clone(), LandingState::Previewing);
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
        let Some(at) = self.runs.iter().position(|view| &view.id == run) else {
            return;
        };
        let mut view = self.runs.remove(at);
        self.closed.remove(run);
        self.resuming.insert(run.clone(), view.status.clone());
        view.items.push(Item::Heiko(prompt));
        view.status = RunStatus::Planning;
        self.runs.insert(0, view);
        cx.notify();
    }

    pub fn set_landing_preview(
        &mut self,
        run: &RunId,
        preview: Result<Landing, String>,
        cx: &mut Context<Self>,
    ) {
        self.landings
            .insert(run.clone(), LandingState::Preview(preview));
        cx.notify();
    }

    /// Puts a landing preview away without landing.
    pub fn cancel_landing(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.landings.remove(run);
        cx.notify();
    }

    /// Lands `run` on its parent.
    pub fn land(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.answering_run(run, |_| Some(Answer::Landed), cx);
        self.landings.insert(run.clone(), LandingState::Landing);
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
                // One that works in several repositories keeps what it
                // has in the others: its card says which one failed.
                let home = self
                    .run(run)
                    .filter(|view| view.repos.len() > 1)
                    .and_then(|view| view.repos.first().cloned());
                match home {
                    Some(home) => self.landing_failed(run, &home, error),
                    None => {
                        self.landings.insert(
                            run.clone(),
                            LandingState::Preview(Err(error)),
                        );
                    }
                }
                cx.notify();
                return;
            }
        };
        // The person who just asked for it follows it to its parent; a
        // chat that waited in the queue lands while they are elsewhere.
        let asked =
            matches!(self.landings.remove(run), Some(LandingState::Landing));
        let Some(child) = self.run(run) else {
            return;
        };
        let parent = match &child.origin {
            Origin::Fork { from, .. } => from.clone(),
            Origin::SubAgent { parent } => parent.clone(),
            Origin::Root => return,
        };
        let home = child.repos.first().cloned();
        let card = LandedCard::from_record(LandingRecord {
            from: run.0.to_string(),
            title: child.title.clone(),
            landing,
            recovered: false,
            kept: false,
            repo: None,
        });
        let changes = card.changes.len();
        if let Some(view) = self.runs.iter_mut().find(|view| view.id == parent)
        {
            view.items.retain(
                |item| !matches!(item, Item::ForkReady { fork } if fork == run),
            );
            view.items.push(Item::Landed(card));
        }
        // One that works in several repositories ends once it landed
        // in each: until then its card says where it stands.
        if let Some(home) = home.filter(|_| {
            self.run(run).is_some_and(|view| view.repos.len() > 1)
        }) {
            self.repo_landings.remove(&(run.clone(), home.clone()));
            if !self.landed_there(run, &home, changes) {
                cx.notify();
                return;
            }
        }
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.ending = Some(Ending::Landed {
                on: parent.clone(),
                changes,
            });
        }
        // Every interface applies this alike; the host keeps it closed. On a
        // phone, do not override a newer Class A reopen (`is_closed == false`).
        if self.draws_remote_views() {
            if self.crdt.is_closed(run) != Some(false) {
                self.closed.insert(run.clone());
            }
        } else {
            self.closed.insert(run.clone());
            self.emit_close_run(run.clone(), cx);
        }
        // Asked for from the inbox, the inbox stays.
        if asked && !matches!(self.route, Route::Inbox { .. }) {
            self.navigate(Route::Run(parent), cx);
        }
    }

    /// Marks `run` landed in `repo` with `changes`: whether it landed
    /// in every repository it works in by now.
    fn landed_there(
        &mut self,
        run: &RunId,
        repo: &heiko_ui_plugin::RepoId,
        changes: usize,
    ) -> bool {
        let Some(view) = self.runs.iter_mut().find(|view| &view.id == run)
        else {
            return false;
        };
        view.settle_landings();
        let landing = view.landing_in(repo);
        landing.landed = Some(changes);
        landing.failed = None;
        landing.forecast = None;
        view.landed_everywhere()
    }

    /// `run`'s landing in `repo` did not happen, for `error`.
    fn landing_failed(
        &mut self,
        run: &RunId,
        repo: &heiko_ui_plugin::RepoId,
        error: String,
    ) {
        self.repo_landings.remove(&(run.clone(), repo.clone()));
        self.forget_answer_of(run);
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.settle_landings();
            view.landing_in(repo).failed = Some(error);
        }
    }

    /// Lands `run` in `repo`, one of the repositories it works in (ADR
    /// 0075), through that repository's queue, with the conflicts its
    /// card showed there confirmed.
    pub fn land_in(
        &mut self,
        run: &RunId,
        repo: &heiko_ui_plugin::RepoId,
        cx: &mut Context<Self>,
    ) {
        let confirmed = self
            .run(run)
            .and_then(|view| {
                view.landings.iter().find(|landing| &landing.repo == repo)
            })
            .and_then(|landing| landing.forecast.as_ref())
            .map(|forecast| forecast.conflicts.clone())
            .unwrap_or_default();
        self.answering_run(run, |_| Some(Answer::Landed), cx);
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.landing_in(repo).failed = None;
        }
        self.repo_landings.insert((run.clone(), repo.clone()));
        cx.emit(WorkspaceEvent::LandIn {
            run: run.clone(),
            repo: repo.clone(),
            confirmed,
        });
        cx.notify();
    }

    /// Lands `run` in every repository it works in and has not landed
    /// in, each through its own queue: one that cannot land leaves the
    /// others as they landed.
    pub fn land_everywhere(&mut self, run: &RunId, cx: &mut Context<Self>) {
        let Some(view) = self.run(run) else {
            return;
        };
        let waiting: Vec<heiko_ui_plugin::RepoId> = view
            .repos
            .iter()
            .filter(|repo| {
                !view.landings.iter().any(|landing| {
                    &landing.repo == *repo && landing.landed.is_some()
                })
            })
            .cloned()
            .collect();
        for repo in waiting {
            self.land_in(run, &repo, cx);
        }
    }

    /// Whether `run` is landing in `repo` now: asked for here, and not
    /// answered yet.
    pub fn is_landing_in(
        &self,
        run: &RunId,
        repo: &heiko_ui_plugin::RepoId,
    ) -> bool {
        self.repo_landings.contains(&(run.clone(), repo.clone()))
    }

    /// What landing `run` in `repo`, a repository it was allowed into
    /// after its home, came to. Landed, that repository's main chat gets
    /// a card for it; the run closes once it landed in each.
    pub fn landed_in(
        &mut self,
        run: &RunId,
        repo: &heiko_ui_plugin::RepoId,
        landing: Result<Landing, String>,
        cx: &mut Context<Self>,
    ) {
        let landing = match landing {
            Ok(landing) => landing,
            Err(error) => {
                self.landing_failed(run, repo, error);
                cx.notify();
                return;
            }
        };
        self.repo_landings.remove(&(run.clone(), repo.clone()));
        let Some(child) = self.run(run) else {
            return;
        };
        let title = child.title.clone();
        let parent = child.origin.parent().cloned();
        let main = self
            .catalog
            .repo_by_id(repo)
            .and_then(|listed| listed.main.clone());
        let card = LandedCard::from_record(LandingRecord {
            from: run.0.to_string(),
            title,
            landing,
            recovered: false,
            kept: false,
            repo: Some(repo.0.to_string()),
        });
        let changes = card.changes.len();
        if let Some(view) = main
            .and_then(|main| self.runs.iter_mut().find(|view| view.id == main))
        {
            view.items.push(Item::Landed(card));
        }
        if self.landed_there(run, repo, changes)
            && let Some(parent) = parent
        {
            self.ended_landed(run, parent, cx);
        }
        cx.notify();
    }

    /// `run` landed in the last repository it works in: it ended,
    /// landed on `parent` with what it brought to its home, and closes.
    fn ended_landed(
        &mut self,
        run: &RunId,
        parent: RunId,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            let changes = view
                .landings
                .first()
                .and_then(|home| home.landed)
                .unwrap_or_default();
            view.ending = Some(Ending::Landed {
                on: parent,
                changes,
            });
        }
        if self.draws_remote_views() {
            if self.crdt.is_closed(run) != Some(false) {
                self.closed.insert(run.clone());
            }
        } else {
            self.closed.insert(run.clone());
            self.emit_close_run(run.clone(), cx);
        }
    }

    /// The asks of runs to work in another repository that wait for
    /// the person, each with its run: what an inbox lists (ADR 0075).
    /// `project` keeps those of one project.
    pub fn repository_asks(
        &self,
        project: Option<&heiko_ui_plugin::ProjectId>,
    ) -> Vec<(&RunView, &crate::view::RepoAsk)> {
        self.runs
            .iter()
            .filter(|view| project.is_none_or(|id| &view.project == id))
            .filter_map(|view| Some((view, view.repo_ask.as_ref()?)))
            .collect()
    }

    /// Answers what `run` asked: it may work in the repository it asked
    /// for, or not. Its card goes once the host heard.
    pub fn answer_repository_ask(
        &mut self,
        run: &RunId,
        allow: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = self.run(run).and_then(|view| view.repo_ask.clone())
        else {
            return;
        };
        let said = if allow {
            format!("You allowed {}", ask.repo)
        } else {
            let home = self
                .run(run)
                .and_then(|view| view.repos.first())
                .and_then(|home| self.catalog.repo_by_id(home))
                .map(|home| home.name.clone());
            match home {
                Some(home) => format!("You kept it to {home}"),
                None => format!("You refused {}", ask.repo),
            }
        };
        self.answering_run(
            run,
            |rank| (rank == Rank::Ask).then_some(Answer::Said(said)),
            cx,
        );
        self.follow = true;
        cx.emit(WorkspaceEvent::AnswerRepositoryAsk {
            run: run.clone(),
            allow,
        });
        cx.notify();
    }

    /// Where `run` waits to land in `repo`, if it does: its place in
    /// that repository's main chat's queue, from 1.
    pub fn queued_in(
        &self,
        run: &RunId,
        repo: &heiko_ui_plugin::RepoId,
    ) -> Option<(usize, &Waiting)> {
        let main = self.catalog.repo_by_id(repo)?.main.as_ref()?;
        self.run(main)?
            .landing_queue
            .iter()
            .enumerate()
            .find(|(_, waiting)| *waiting.run == *run.0)
            .map(|(at, waiting)| (at + 1, waiting))
    }

    /// A landing heiko finished as it started, after closing in its
    /// middle: the parent's chat gets its card, unless history brought
    /// it already, and the child is closed, landed. Nothing opens.
    pub fn landing_finished(
        &mut self,
        record: LandingRecord,
        cx: &mut Context<Self>,
    ) {
        let run = RunId(record.from.as_str().into());
        // In a repository it was allowed into: that one's main chat
        // gets the card.
        if let Some(repo) = &record.repo {
            let repo = heiko_ui_plugin::RepoId(repo.as_str().into());
            let shown = self
                .catalog
                .repo_by_id(&repo)
                .and_then(|listed| listed.main.as_ref())
                .and_then(|main| self.run(main))
                .is_some_and(|view| {
                    view.items.iter().any(|item| {
                        matches!(item, Item::Landed(card) if card.from == run)
                    })
                });
            if !shown {
                self.landed_in(&run, &repo, Ok(record.landing), cx);
            }
            return;
        }
        let Some(parent) = self
            .run(&run)
            .and_then(|child| child.origin.parent().cloned())
        else {
            return;
        };
        let changes = record.landing.changes.len();
        if let Some(view) = self.runs.iter_mut().find(|view| view.id == parent)
        {
            view.items.retain(
                |item| !matches!(item, Item::ForkReady { fork } if *fork == run),
            );
            let shown = view.items.iter().any(
                |item| matches!(item, Item::Landed(card) if card.from == run),
            );
            if !shown {
                view.items
                    .push(Item::Landed(LandedCard::from_record(record)));
            }
        }
        // One that works in several repositories ends once it landed in
        // each.
        let home = self
            .run(&run)
            .filter(|view| view.repos.len() > 1)
            .and_then(|view| view.repos.first().cloned());
        if let Some(home) = home
            && !self.landed_there(&run, &home, changes)
        {
            cx.notify();
            return;
        }
        if let Some(view) = self.runs.iter_mut().find(|view| view.id == run) {
            view.ending = Some(Ending::Landed {
                on: parent,
                changes,
            });
        }
        if self.draws_remote_views() {
            if self.crdt.is_closed(&run) != Some(false) {
                self.closed.insert(run.clone());
            }
        } else {
            self.closed.insert(run.clone());
            self.emit_close_run(run, cx);
        }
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
        let run = RunId(record.from.as_str().into());
        let Some(parent) = self
            .run(&run)
            .and_then(|child| child.origin.parent().cloned())
        else {
            return;
        };
        let card = LandedCard::from_record(record);
        for view in self.runs.iter_mut() {
            if view.id == parent {
                view.items.retain(
                    |item| !matches!(item, Item::ForkReady { fork } if *fork == run),
                );
            }
            if view.id == parent || view.id == run {
                view.items.push(Item::Landed(card.clone()));
            }
        }
        cx.notify();
    }

    /// Asks before dropping `run`, a child run.
    pub fn ask_drop(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.landings.insert(run.clone(), LandingState::ConfirmDrop);
        cx.notify();
    }

    /// Drops `run`: its own changes are abandoned, and it closes.
    pub fn drop_child(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.answering_run(
            run,
            |_| Some(Answer::Said("You dropped it".into())),
            cx,
        );
        self.landings.insert(run.clone(), LandingState::Dropping);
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
            self.landings
                .insert(run.clone(), LandingState::Preview(Err(error)));
            cx.notify();
            return;
        }
        let asked =
            matches!(self.landings.remove(run), Some(LandingState::Dropping));
        let parent = self.run(run).and_then(|child| match &child.origin {
            Origin::Fork { from, .. } => Some(from.clone()),
            Origin::SubAgent { parent } => Some(parent.clone()),
            Origin::Root => None,
        });
        if let Some(view) = parent.as_ref().and_then(|parent| {
            self.runs.iter_mut().find(|view| &view.id == parent)
        }) {
            view.items.retain(
                |item| !matches!(item, Item::ForkReady { fork } if fork == run),
            );
        }
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.ending = Some(Ending::Dropped);
        }
        // Every interface applies this alike; the host keeps it closed. On a
        // phone, do not override a newer Class A reopen (`is_closed == false`).
        if self.draws_remote_views() {
            if self.crdt.is_closed(run) != Some(false) {
                self.closed.insert(run.clone());
            }
        } else {
            self.closed.insert(run.clone());
            self.emit_close_run(run.clone(), cx);
        }
        // Asked for from the inbox, the inbox stays.
        let from_inbox = matches!(self.route, Route::Inbox { .. });
        if let Some(parent) = parent.filter(|_| {
            (asked && !from_inbox) || self.route == Route::Run(run.clone())
        }) {
            self.navigate(Route::Run(parent), cx);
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
            self.landings.remove(&RunId(waiting.run.as_str().into()));
        }
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == main) {
            view.landing_queue = queue;
            view.main_conflicts = conflicts;
        }
        cx.notify();
    }

    /// Where `run` waits to land, if it does: its place in its main
    /// chat's queue, from 1, and what the host last found of it.
    pub fn queued(&self, run: &RunId) -> Option<(usize, &Waiting)> {
        let parent = self.run(run)?.origin.parent()?;
        self.run(parent)?
            .landing_queue
            .iter()
            .enumerate()
            .find(|(_, waiting)| *waiting.run == *run.0)
            .map(|(at, waiting)| (at + 1, waiting))
    }

    /// Takes `run` out of its main chat's landing queue.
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
