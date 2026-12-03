//! Composer submission, chat start/steer/resume, unread counters, alerts, and escape.

use gpui::{Context, Focusable as _, Window};
use heiko_agent::tool::RunId;

use super::{
    COMPOSER_NOTE_FOR,
    Dialog,
    NEW_RUN_PLACEHOLDER,
    Workspace,
    WorkspaceEvent,
    fork::replies,
};
use crate::{
    models::ModelChoice,
    route::Route,
    view::{Origin, RunStatus, RunView},
};

impl Workspace {
    pub fn composer_text<'a>(&self, cx: &'a gpui::App) -> &'a str {
        self.composer.read(cx).text()
    }

    /// What the composer says while it is empty.
    pub fn composer_placeholder<'a>(&self, cx: &'a gpui::App) -> &'a str {
        self.composer.read(cx).placeholder()
    }

    /// The note a plugin left over the composer, while it shows.
    pub fn composer_note(&self) -> Option<&str> {
        self.composer_note.as_ref().map(|(text, _)| text.as_ref())
    }

    /// Shows `text` over the composer for a few seconds, in place of any
    /// note before it.
    pub(crate) fn show_composer_note(
        &mut self,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let gone = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COMPOSER_NOTE_FOR).await;
            let _ = this.update(cx, |ws, cx| {
                ws.composer_note = None;
                cx.notify();
            });
        });
        self.composer_note = Some((text.into(), gone));
        cx.notify();
    }

    /// Puts `text` in the composer, as if typed.
    pub fn set_composer(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.composer
            .update(cx, |input, cx| input.set_text(text, cx));
        self.composer_changed(cx);
    }

    pub fn submit_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        self.submit(text, cx);
    }

    fn submit(&mut self, text: String, cx: &mut Context<Self>) {
        self.submit_in(text, None, cx);
    }

    /// Sends the composer's `text`, or runs it when it is a command.
    pub(super) fn submit_in(
        &mut self,
        text: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.clear_composer_draft(cx);
        if self.run_slash(&text, window, cx) {
            return;
        }
        self.send(text, cx);
    }

    pub(crate) fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let (text, images) = self.take_attachments(text, cx);
        if let Some((run, turn)) = self.forking.take() {
            cx.emit(WorkspaceEvent::Fork {
                run,
                turn: Some(turn),
                prompt: text,
                model: self.fork_model.clone(),
                images,
            });
            self.sync_placeholder(cx);
            self.sync_composer_draft(cx);
            cx.notify();
            return;
        }
        match self.shown_run() {
            Some(run) => {
                let run = run.id.clone();
                self.say_with(&run, text, images, cx);
            }
            // Beside an item of the inbox that is no run's there is
            // nothing to write to.
            None if matches!(self.route, Route::Inbox { .. }) => {}
            None => self.start_in_repo_with(text, images, cx),
        }
        cx.notify();
    }

    /// Starts a run on `text` in the selected repository: a chat forked
    /// from its main, or main itself while nothing was said in it.
    pub(crate) fn start_in_repo(
        &mut self,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.start_in_repo_with(text, Vec::new(), cx);
    }

    /// [`Self::start_in_repo`], with `images` going with the text.
    fn start_in_repo_with(
        &mut self,
        text: String,
        images: Vec<heiko_ai::message::ImageContent>,
        cx: &mut Context<Self>,
    ) {
        let repo = self.selected_repo().unwrap_or_default().to_owned();
        let issue = self.start_issue();
        // A run on an issue there already is a chat of its own, which
        // the host records the issue on.
        if let Some(main) = self.fresh_main(&repo).filter(|_| issue.is_none())
        {
            // The model picked for the new run.
            self.run_models
                .insert(main.clone(), self.next_model.clone());
            self.navigate(Route::Run(main.clone()), cx);
            self.say_with(&main, text, images, cx);
            return;
        }
        let Some(project) = self.selected_project().cloned() else {
            return;
        };
        cx.emit(WorkspaceEvent::NewRun {
            prompt: text,
            model: self.next_model.clone(),
            project,
            repo,
            images,
            issue,
        });
        self.new_run_issue = None;
    }

    /// Sends `text` to `run`, with the model picked for it or the one it
    /// was on, should it go on. It shows once the host takes it
    /// ([`HostUpdate::Steered`] or [`HostUpdate::Resumed`]), on every
    /// interface alike. Whether it went: a chat that landed or was
    /// dropped takes no more messages.
    pub fn say(
        &mut self,
        run: &RunId,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.say_with(run, text, Vec::new(), cx)
    }

    /// [`Self::say`], with `images` going with the text.
    fn say_with(
        &mut self,
        run: &RunId,
        text: String,
        images: Vec<heiko_ai::message::ImageContent>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(on) = self
            .run(run)
            .filter(|view| view.ending.is_none())
            .map(|view| self.default_of(view))
        else {
            return false;
        };
        let model = self.run_models.remove(run).unwrap_or(on);
        // A message to a run that waits on the person answers it.
        self.answering_run(
            run,
            |rank| {
                let said = match rank {
                    crate::inbox::Rank::Ask => "You answered in your own words",
                    crate::inbox::Rank::Land => "You asked for a change",
                    crate::inbox::Rank::Stopped => "You continued it",
                    crate::inbox::Rank::Held | crate::inbox::Rank::Move => {
                        return None;
                    }
                };
                Some(crate::inbox::Answer::Said(said.into()))
            },
            cx,
        );
        self.follow = true;
        // Opening a run via `Say` is a Class A CRDT edit (symmetric with
        // `CloseRun`), except on main chats which are never closed.
        let class_a = if !self.is_main(run) {
            let stamp = self.tick_hlc();
            let replica = self.hlc.replica();
            let delta = self.crdt.set_closed(run, false, replica, stamp);
            self.project_class_a();
            Some(super::ClassAStamp::new(stamp, Some(delta)))
        } else {
            None
        };
        cx.emit(WorkspaceEvent::Say {
            run: run.clone(),
            text,
            model,
            images,
            class_a,
        });
        true
    }

    /// The host took `prompt` for `run`: it shows, the run moves to the
    /// top of the list, and it opens again if it was closed.
    pub(super) fn resumed(
        &mut self,
        run: &RunId,
        prompt: String,
        pictures: Vec<crate::view::Picture>,
        model: &ModelChoice,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.runs.iter().position(|view| &view.id == run) else {
            return;
        };
        let mut view = self.runs.remove(at);
        view.switch_model(&model.model, model.effort.label());
        if self.crdt.is_closed(run) != Some(true) {
            self.closed.remove(run);
        }
        self.resuming.insert(run.clone(), view.status.clone());
        view.push_user(prompt);
        view.push_pictures(pictures);
        view.status = RunStatus::Planning;
        self.runs.insert(0, view);
        self.after_update(cx);
    }

    /// The host could not go on with the run: it ends as it had, without
    /// the message.
    /// Names `run` `title`, in the list and under its parent.
    pub fn retitle(
        &mut self,
        run: &RunId,
        title: String,
        cx: &mut Context<Self>,
    ) {
        for view in &mut self.runs {
            if &view.id == run {
                view.title.clone_from(&title);
            }
            for child in &mut view.children {
                if &child.id == run {
                    child.title.clone_from(&title);
                }
            }
        }
        cx.notify();
    }

    pub fn resume_failed(&mut self, run: &RunId, cx: &mut Context<Self>) {
        let Some(status) = self.resuming.remove(run) else {
            return;
        };
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.status = status;
            if matches!(view.items.last(), Some(crate::view::Item::Pictures(_)))
            {
                view.items.pop();
            }
            if matches!(view.items.last(), Some(crate::view::Item::User(_))) {
                view.items.pop();
            }
        }
        self.after_update(cx);
    }

    /// Whether the composer's message goes on with the open, finished
    /// run.
    pub(crate) fn continues_chat(&self) -> bool {
        self.forking.is_none()
            && self.shown_run().is_some_and(|run| !run.status.is_live())
    }

    pub(crate) fn submit_from_button(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().trim().to_owned();
        if !text.is_empty() {
            self.clear_composer_draft(cx);
            self.composer.update(cx, |input, cx| input.clear(cx));
            self.submit(text, cx);
        }
    }

    pub(super) fn after_update(&mut self, cx: &mut Context<Self>) {
        self.settle_inbox(cx);
        self.mark_open_seen();
        self.sync_placeholder(cx);
        cx.notify();
    }

    /// The replies of `run` the user has not seen: the run's pill.
    pub fn unread(&self, run: &RunView) -> usize {
        replies(run)
            .saturating_sub(self.seen.get(&run.id).copied().unwrap_or(0))
    }

    pub(super) fn mark_all_seen(&mut self) {
        for run in &self.runs {
            self.seen.insert(run.id.clone(), replies(run));
        }
    }

    /// The run on screen has nothing unread.
    pub(super) fn mark_open_seen(&mut self) {
        let open = match &self.route {
            Route::Run(id) => Some(id.clone()),
            _ => None,
        };
        if let Some(run) = open.and_then(|id| self.run(&id)) {
            self.seen.insert(run.id.clone(), replies(run));
        }
    }

    /// Closes a conversation: it leaves the sidebar, and stops if it is
    /// going. History keeps it, and a message to it opens it again.
    /// Closes a conversation from its phone screen, which has no
    /// sidebar to hover: back to the list of conversations.
    pub fn close_run_to_list(&mut self, run: &RunId, cx: &mut Context<Self>) {
        self.close_run(run, cx);
        self.back_stack.clear();
        self.route = Route::Runs;
        self.entered(cx);
        cx.notify();
    }

    pub fn close_run(&mut self, run: &RunId, cx: &mut Context<Self>) {
        // A repository's main chat stays open.
        if self.is_main(run) {
            return;
        }
        self.answering_run(
            run,
            |_| Some(crate::inbox::Answer::Said("You closed it".into())),
            cx,
        );
        if self.run(run).is_some_and(|view| view.status.is_live()) {
            cx.emit(WorkspaceEvent::Cancel { run: run.clone() });
        }
        // It leaves the sidebar once the host takes it
        // (`HostUpdate::Closed`), on every interface alike.
        self.hovered_run = None;
        self.emit_close_run(run.clone(), cx);
        // Closed from the inbox, the inbox stays: its next item takes
        // the row.
        if matches!(self.route, Route::Inbox { .. }) {
            self.entered(cx);
        } else if self.route.run() == Some(run)
            || self.current.as_ref() == Some(run)
        {
            // Show the next open conversation, or a new one.
            let next = self
                .runs
                .iter()
                .find(|view| {
                    &view.id != run
                        && !self.closed.contains(&view.id)
                        && view.origin == Origin::Root
                })
                .map(|view| view.id.clone());
            self.current = next.clone();
            self.back_stack.clear();
            self.route = match next {
                Some(next) => Route::Run(next),
                None => Route::NewRun,
            };
            self.entered(cx);
        }
        // It left the inbox at once: Done says so.
        self.settle_inbox(cx);
        cx.notify();
    }

    pub fn is_closed(&self, run: &RunId) -> bool {
        self.closed.contains(run)
    }

    pub fn hover_run(
        &mut self,
        run: &RunId,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let now = if hovered {
            Some(run.clone())
        } else if self.hovered_run.as_ref() == Some(run) {
            None
        } else {
            return;
        };
        if self.hovered_run != now {
            self.hovered_run = now;
            cx.notify();
        }
    }

    pub(crate) fn sync_placeholder(&mut self, cx: &mut Context<Self>) {
        let live = self.is_live();
        let forking = self.forking.is_some();
        let continues = self.continues_chat();
        let hint = self.composer_hint().map(|hint| hint.placeholder);
        let on_issue = matches!(self.route, Route::Issue { .. });
        // Beside an item of the inbox the composer says what a message
        // does about it.
        let waits = self
            .inbox_item()
            .and_then(|item| item.run)
            .map(|(_, rank)| rank);
        self.composer.update(cx, |input, _| {
            input.set_placeholder(if forking {
                "What should the fork try instead?"
            } else if let Some(rank) = waits {
                match rank {
                    crate::inbox::Rank::Ask | crate::inbox::Rank::Held => {
                        "Or answer in your own words"
                    }
                    crate::inbox::Rank::Stopped => "Tell it what to do next",
                    crate::inbox::Rank::Land | crate::inbox::Rank::Move => {
                        "Ask for a change before landing"
                    }
                }
            } else if live {
                "Steer the run"
            } else if continues {
                "Reply to go on with this run"
            } else if on_issue {
                "Add anything the run should know"
            } else {
                hint.as_deref().unwrap_or(NEW_RUN_PLACEHOLDER)
            })
        });
    }

    /// A plugin's suggestion for the next run in the selected repository,
    /// while the composer starts one (ADR 0063).
    pub(crate) fn composer_hint(
        &self,
    ) -> Option<heiko_ui_plugin::points::ComposerHint> {
        if self.forking.is_some() || self.shown_run().is_some() {
            return None;
        }
        let at = heiko_ui_plugin::points::AtProject {
            project: self.selected_project()?.clone(),
        };
        self.contributions(heiko_ui_plugin::points::COMPOSER_HINT, &at)
            .into_iter()
            .next()
    }

    /// Tab in an empty composer that shows a suggestion: its prompt goes
    /// in, to send as it is or change first.
    pub(crate) fn take_composer_hint(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let composer = self.composer.read(cx);
        if !composer.focus_handle(cx).is_focused(window)
            || !composer.text().trim().is_empty()
        {
            return false;
        }
        let Some(hint) = self.composer_hint() else {
            return false;
        };
        self.composer
            .update(cx, |input, cx| input.set_text(hint.prompt, cx));
        cx.notify();
        true
    }

    /// Whether the run on screen is going.
    pub(super) fn is_live(&self) -> bool {
        self.shown_run().is_some_and(|run| run.status.is_live())
    }

    // Onboarding.

    // Pairing a phone.

    /// Asks for less motion: onboarding's loops, ripples and comets
    /// stop, and its transitions become plain fades.
    pub fn set_reduce_motion(&mut self, reduce: bool, cx: &mut Context<Self>) {
        self.reduce_motion = reduce;
        cx.notify();
    }

    pub fn reduce_motion(&self) -> bool {
        self.reduce_motion
    }

    /// Shows a dialog: something failed that the user asked for.
    pub fn show_alert(
        &mut self,
        title: impl Into<String>,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.dialog = Some(Dialog {
            title: title.into(),
            message: message.into(),
        });
        cx.notify();
    }

    /// The open dialog's title and message.
    pub fn alert(&self) -> Option<(&str, &str)> {
        self.dialog
            .as_ref()
            .map(|dialog| (dialog.title.as_str(), dialog.message.as_str()))
    }

    pub fn dismiss_alert(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }

    /// Esc: closes a dialog if one is open, else goes back.
    pub fn escape(&mut self, cx: &mut Context<Self>) {
        if self.slash_dismiss(cx) {
        } else if self.dialog.is_some() {
            self.dismiss_alert(cx);
        } else if self.plan_alert.take().is_some() {
            cx.notify();
        } else if self.searching {
            self.close_search(cx);
        } else if self.project_menu.is_some() {
            self.project_menu = None;
            cx.notify();
        } else if self.picker.is_some() {
            self.close_picker(cx);
        } else {
            self.back(cx);
        }
    }

    // Pull requests.

    // Layouts.
}
