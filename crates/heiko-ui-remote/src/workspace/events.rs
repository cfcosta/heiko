//! HostUpdate application, run-event streaming, history loading, and frame sizing.

use std::time::Duration;

use gpui::Context;
use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::dot::Hlc;

use super::{
    AddTo,
    ClassAStamp,
    HashSet,
    SystemBars,
    Workspace,
    WorkspaceEvent,
    fork::replies,
};
use crate::{
    catalog::Catalog,
    class_a::{ClassAState, PersistedClassA, now_nanos},
    route::Route,
    setup::SetupStep,
    theme::PHONE_MAX,
    update::HostUpdate,
    view::{RunUpdate, RunView},
};

impl WorkspaceEvent {
    /// Returns the causal Class A `(stamp, delta)` carried on this event, if
    /// any.
    pub fn class_a_stamp(&self) -> Option<(Hlc, Option<ClassAState>)> {
        let stamp = match self {
            Self::Ui { class_a, .. }
            | Self::PluginRecord { class_a, .. }
            | Self::CloseRun { class_a, .. }
            | Self::Say { class_a, .. }
            | Self::SetDefaultModel { class_a, .. }
            | Self::HideModel { class_a, .. }
            | Self::HideProject { class_a, .. } => class_a.as_ref()?,
            _ => return None,
        };
        Some((stamp.stamp, stamp.delta.as_deref().cloned()))
    }
}

impl Workspace {
    pub fn runs(&self) -> &[RunView] {
        &self.runs
    }

    pub fn run(&self, id: &RunId) -> Option<&RunView> {
        self.runs.iter().find(|run| &run.id == id)
    }

    /// The run the composer and inspector act on.
    pub fn current(&self) -> Option<&RunView> {
        self.current.as_ref().and_then(|id| self.run(id))
    }

    /// The run on screen: the current one, on its own screens. The
    /// inbox shows the run its selected item is about; a new run's
    /// screen, the board and a phone's lists show none, and what is
    /// written there starts a run.
    pub(crate) fn shown_run(&self) -> Option<&RunView> {
        match &self.route {
            Route::Inbox { .. } => {
                self.inbox_run().and_then(|run| self.run(&run))
            }
            Route::NewRun
            | Route::Runs
            | Route::More
            | Route::Issues { .. }
            | Route::Issue { .. } => None,
            _ => self.current(),
        }
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Restores persisted Class A CRDT state and monotonic [`HlcClock`] (e.g.
    /// phone cold-start from `class_a.cbor`), projecting visible UI fields.
    pub fn restore_class_a(
        &mut self,
        persisted: PersistedClassA,
        cx: &mut Context<Self>,
    ) {
        self.crdt = persisted.state;
        self.hlc = persisted.hlc;
        self.project_class_a();
        self.sync_composer_draft(cx);
        cx.notify();
    }

    /// Snapshot of this workspace's Class A CRDT state and monotonic
    /// [`HlcClock`] for durable persistence (`class_a.cbor`).
    pub fn persisted_class_a(&self) -> PersistedClassA {
        PersistedClassA {
            version: 1,
            state: self.crdt.clone(),
            hlc: self.hlc,
        }
    }

    /// Overrides the wall-clock source (in nanoseconds since UNIX epoch) used
    /// for HLC ticking/receiving, allowing tests to simulate backwards clocks.
    pub fn set_clock(&mut self, clock: Option<std::rc::Rc<dyn Fn() -> u64>>) {
        self.clock = clock;
    }

    pub(crate) fn now(&self) -> u64 {
        self.clock.as_ref().map_or_else(now_nanos, |f| f())
    }

    /// Clears local Class A CRDT state when switching a phone to a different
    /// computer so the previous computer's state never merges into the new one.
    pub fn reset_crdt(&mut self) {
        self.crdt = ClassAState::new();
        // The new computer may hold dots this phone minted when it was
        // paired before: an empty context would mint them again.
        self.hlc = self.hlc.with_fresh_replica();
    }

    pub fn crdt(&self) -> &ClassAState {
        &self.crdt
    }

    pub(crate) fn tick_hlc(&mut self) -> Hlc {
        let now = self.now();
        self.hlc.tick(now)
    }

    pub(crate) fn sync_next_model(&mut self) {
        if !self.next_model_picked {
            self.next_model = self.catalog.models.default_for("coder");
        }
    }

    /// Projects the winning Class A CRDT values into the workspace's visible
    /// `ui_state`, `closed`, and `catalog.models.settings`.
    pub(crate) fn project_class_a(&mut self) {
        self.replica().project_class_a();
        self.sync_next_model();
    }

    /// The `ClassAState.drafts` key for what `self.composer` is currently
    /// writing to, or `None` when the current route does not show the
    /// composer.
    pub(crate) fn composer_draft_key(&self) -> Option<String> {
        if let Some((run, turn)) = &self.forking {
            return Some(format!("draft.fork.{run}.{turn}"));
        }
        match &self.route {
            Route::Run(run) => Some(format!("draft.run.{run}")),
            // What is written beside an item of the inbox is for its
            // run.
            Route::Inbox { .. } => {
                self.inbox_run().map(|run| format!("draft.run.{run}"))
            }
            Route::NewRun => Some("draft.new".to_owned()),
            Route::Issue { issue } => Some(format!("draft.issue.{issue}")),
            _ => None,
        }
    }

    /// Loads the winning CRDT draft for the current composer route into
    /// `self.composer` whenever the route changed or a remote CRDT merge
    /// updated the current draft.
    pub(crate) fn sync_composer_draft(&mut self, cx: &mut Context<Self>) {
        let key = self.composer_draft_key();
        let route_changed = key != self.composer_draft_key_loaded;
        self.composer_draft_key_loaded = key.clone();
        let Some(key) = key else {
            return;
        };
        let target = self
            .crdt
            .draft_value(crate::class_a::COMPOSER_DRAFT_PLUGIN, &key)
            .flatten()
            .unwrap_or("")
            .to_owned();
        if route_changed || target != self.composer_draft_shown {
            self.composer_draft_shown = target.clone();
            if self.composer.read(cx).text() != target {
                self.composer.update(cx, |input, cx| {
                    if route_changed {
                        input.set_text(target, cx);
                    } else {
                        input.set_text_preserving_cursor(target, cx);
                    }
                });
            }
        }
    }

    /// Records a local edit to `self.composer` in the collaborative CRDT
    /// (`DraftSlot`) and broadcasts the minimal causal delta.
    pub(crate) fn set_composer_draft(
        &mut self,
        key: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let value =
            (!text.is_empty()).then_some(serde_json::Value::String(text));
        let event = heiko_ui_plugin::UiEvent {
            plugin: crate::class_a::COMPOSER_DRAFT_PLUGIN.to_owned(),
            key: key.clone(),
            value: value.clone(),
        };
        let stamp = self.tick_hlc();
        let replica = self.hlc.replica();
        let delta = self.crdt.set_ui(
            crate::class_a::COMPOSER_DRAFT_PLUGIN,
            key,
            value,
            replica,
            stamp,
        );
        self.project_class_a();
        if !delta.is_empty() {
            cx.emit(WorkspaceEvent::Ui {
                event,
                class_a: Some(ClassAStamp::new(stamp, Some(delta))),
            });
        }
    }

    /// Clears the active composer draft in the collaborative CRDT before a
    /// submission so every device clears the draft without echoing back.
    pub(crate) fn clear_composer_draft(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.composer_draft_key() else {
            return;
        };
        self.composer_draft_key_loaded = Some(key.clone());
        let had_text = !self.composer_draft_shown.is_empty()
            || self
                .crdt
                .draft_value(crate::class_a::COMPOSER_DRAFT_PLUGIN, &key)
                .flatten()
                .is_some();
        self.composer_draft_shown.clear();
        if had_text {
            self.set_composer_draft(key, String::new(), cx);
        }
    }

    /// Stamps `run` as closed in the local Class A CRDT and emits
    /// [`WorkspaceEvent::CloseRun`].
    pub(crate) fn emit_close_run(
        &mut self,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        let event = self.replica().stamp_close_run(run);
        self.sync_next_model();
        self.bump_runs_shape();
        cx.emit(event);
    }

    pub fn set_catalog(&mut self, catalog: Catalog, cx: &mut Context<Self>) {
        // The query box starts from the store's sample, until typed in.
        let typed = self.query.read(cx).text().to_owned();
        if typed.trim().is_empty() || typed == self.catalog.store.sample_query {
            let sample = catalog.store.sample_query.clone();
            self.query
                .update(cx, |input, cx| input.set_text(sample, cx));
        }
        let known: HashSet<heiko_ui_plugin::ProjectId> = self
            .catalog
            .listed_projects()
            .map(|project| project.id.clone())
            .collect();
        let signed_in = !self.catalog.pull_requests && catalog.pull_requests;
        self.replica().set_catalog(catalog);
        self.sync_next_model();
        self.restore_projects();
        if let Some(expected) = self.awaiting_new_project.clone() {
            let created = self
                .catalog
                .listed_projects()
                .find(|p| !known.contains(&p.id) && p.name == expected)
                .or_else(|| {
                    self.catalog
                        .listed_projects()
                        .find(|p| !known.contains(&p.id))
                })
                .or_else(|| {
                    self.catalog.listed_projects().find(|p| p.name == expected)
                })
                .map(|p| p.id.clone());
            if let Some(id) = created {
                self.awaiting_new_project = None;
                self.project = Some(id.clone());
                if matches!(self.adding_to, AddTo::New(_)) {
                    self.adding_to = AddTo::Project(id.clone());
                }
                if self.open_projects.insert(id) {
                    self.emit_open_projects(cx);
                }
            }
        }
        self.rebuild_plugin_keys();
        if signed_in {
            self.forge_signed_in(cx);
        }
        // A plugin's suggestion for the composer may have come with it.
        self.sync_placeholder(cx);
        self.bump_runs_shape();
        cx.notify();
    }

    /// Current structural run-shape version for observers (like landing
    /// forecasts) that only care about run lifecycle / repo / closed changes.
    pub fn runs_shape_version(&self) -> u64 {
        self.runs_shape_version
    }

    pub(crate) fn bump_runs_shape(&mut self) {
        self.runs_shape_version = self.runs_shape_version.wrapping_add(1);
    }

    /// Whether `event` is a pure streaming token delta (`TextDelta`,
    /// `ThinkingDelta`, or `ToolCallDelta`) that does not alter run lifecycle,
    /// composer placeholder, reply counts, or remote plugin views.
    pub fn is_streaming_delta(event: &RunEvent) -> bool {
        matches!(
            event,
            RunEvent::TextDelta { .. }
                | RunEvent::ThinkingDelta { .. }
                | RunEvent::ToolCallDelta { .. }
        )
    }

    /// Adds a run at the top of the list and opens it. A fork is listed
    /// under the run it came from, too.
    pub fn push_run(&mut self, run: RunView, cx: &mut Context<Self>) {
        let id = run.id.clone();
        self.replica().push_run(run);
        self.bump_runs_shape();
        self.navigate(Route::Run(id), cx);
    }

    /// Applies what the host says, and echoes it while mirrored. What
    /// the person answered in the inbox goes to Done once the host's
    /// word took its item out of Waiting.
    pub fn apply(&mut self, update: HostUpdate, cx: &mut Context<Self>) {
        let _span = heiko_perf::span("apply", update.kind());
        if self.mirrored {
            cx.emit(update.clone());
        }
        self.apply_update(update, cx);
        self.settle_inbox(cx);
        self.settle_inbox_route();
    }

    fn apply_update(&mut self, update: HostUpdate, cx: &mut Context<Self>) {
        match update {
            HostUpdate::Event(event) => self.apply_event(&event, cx),
            HostUpdate::History(runs) => self.add_history(runs, cx),
            HostUpdate::Run(run) => self.push_run(*run, cx),
            HostUpdate::Catalog(catalog) => self.set_catalog(*catalog, cx),
            HostUpdate::Alert { title, message } => {
                self.show_alert(title, message, cx)
            }
            HostUpdate::Stopped(stopped) => self.show_stopped(stopped, cx),
            HostUpdate::QueryResult(result) => {
                self.set_query_result(result, cx)
            }
            HostUpdate::PullRequest { run, pr } => {
                self.set_pull_request(&run, *pr, cx)
            }
            HostUpdate::PullRequestState { run, state } => {
                self.set_pull_request_state(&run, state, cx)
            }
            HostUpdate::PullRequestMerged { run, prs } => {
                self.set_pull_request_merged(&run, prs, cx)
            }
            HostUpdate::LandingPreview { run, preview } => {
                self.set_landing_preview(&run, preview, cx)
            }
            HostUpdate::Landed { run, landing } => {
                self.landed(&run, landing, cx)
            }
            HostUpdate::Dropped { run, result } => {
                self.dropped(&run, result, cx)
            }
            HostUpdate::LandingQueue {
                main,
                queue,
                conflicts,
            } => self.set_landing_queue(&main, queue, conflicts, cx),
            HostUpdate::LandingFinished(record) => {
                self.landing_finished(record, cx)
            }
            HostUpdate::LandedItself(record) => self.landed_itself(record, cx),
            HostUpdate::HeikoTurn { run, prompt } => {
                self.heiko_turn(&run, prompt, cx)
            }
            HostUpdate::CallEnded {
                run,
                ended,
                text,
                turn,
            } => self.call_ended(&run, &ended, text, turn, cx),
            HostUpdate::BranchCode { main, fork, code } => {
                self.set_branch_code(&main, &fork, code, cx)
            }
            HostUpdate::Resumed {
                run,
                prompt,
                model,
                pictures,
            } => self.resumed(&run, prompt, pictures, &model, cx),
            HostUpdate::Picture {
                picture,
                data,
                error,
            } => self.picture_came(&picture, data, error.as_deref(), cx),
            HostUpdate::ResumeFailed(run) => self.resume_failed(&run, cx),
            HostUpdate::Views { answers } => self.take_views(answers, cx),
            HostUpdate::Called {
                id,
                plugin,
                requests,
            } => self.called_back(id, &plugin, requests, cx),
            HostUpdate::PluginFetched { plugin, key, reply } => {
                self.tree_widgets
                    .borrow_mut()
                    .fetched(&plugin, &key, &reply);
                cx.notify();
            }
            HostUpdate::PluginReply {
                plugin,
                reply,
                asker,
            } => {
                self.plugin_reply(&plugin, reply, asker, cx);
            }
            HostUpdate::Titled { run, title } => self.retitle(&run, title, cx),
            HostUpdate::Repo { project, repo } => {
                self.add_repo(project, *repo, cx);
            }
            HostUpdate::Setup(update) => self.update_setup(update, cx),
            HostUpdate::Snapshot(synced) => {
                self.restore(*synced, cx);
                self.ask_views_again();
            }
            update @ (HostUpdate::Reasoned { .. }
            | HostUpdate::Forecast { .. }
            | HostUpdate::RepoForecast { .. }
            | HostUpdate::Steered { .. }
            | HostUpdate::Pictures { .. }
            | HostUpdate::PluginRecord { .. }
            | HostUpdate::PluginFold { .. }
            | HostUpdate::PluginFolded { .. }
            | HostUpdate::Ui(_)
            | HostUpdate::UiState(_)
            | HostUpdate::ClassADelta(_)
            | HostUpdate::BranchKept(_)) => {
                let out = self.replica().apply_update(&update);
                if out.runs_shape_changed {
                    self.bump_runs_shape();
                }
                if self.mirrored {
                    for echoed in out.mirror_updates {
                        cx.emit(echoed);
                    }
                }
                if let Some(ev) = out.close_run {
                    cx.emit(ev);
                }
                match &update {
                    HostUpdate::UiState(_) => {
                        self.sync_next_model();
                        cx.notify();
                    }
                    HostUpdate::ClassADelta(_) => {
                        self.sync_next_model();
                        self.sync_composer_draft(cx);
                        cx.notify();
                    }
                    HostUpdate::PluginRecord { .. }
                    | HostUpdate::PluginFold { .. } => {
                        if !self.draws_remote_views() {
                            cx.notify();
                        }
                    }
                    HostUpdate::PluginFolded { .. } => {
                        if self.draws_remote_views() {
                            cx.notify();
                        }
                    }
                    _ => cx.notify(),
                }
            }
            HostUpdate::MerkleReply { .. }
            | HostUpdate::MerklePut { .. }
            | HostUpdate::RootHeartbeat(..) => {
                // Handled by the phone's `remote` sync engine; no direct UI
                // mutation on desktop.
            }
        }
    }

    /// Echo what the host applies as [`HostUpdate`] events, or stop.
    pub fn set_mirrored(&mut self, mirrored: bool) {
        self.mirrored = mirrored;
    }

    /// What this workspace shows, for an interface that just connected.
    pub fn snapshot(&self) -> HostUpdate {
        HostUpdate::Snapshot(Box::new(self.synced()))
    }

    pub(super) fn settle_replaced_runs(&mut self, cx: &mut Context<Self>) {
        let live: std::collections::HashSet<&RunId> =
            self.runs.iter().map(|run| &run.id).collect();
        self.run_ui.retain_live(&live);
        self.open_notes.retain(|(id, _)| live.contains(id));
        self.landings.retain_live(&live);
        if self
            .current
            .as_ref()
            .is_none_or(|id| self.run(id).is_none())
        {
            self.current = self.runs.first().map(|run| run.id.clone());
        }
        if self.route.run().is_some_and(|id| self.run(id).is_none()) {
            self.back_stack.clear();
            self.route = Route::inbox();
            self.entered(cx);
        }
        self.listed = None;
        self.bump_runs_shape();
        cx.notify();
    }

    /// Adds runs from earlier sessions below the ones already shown.
    pub fn add_history(&mut self, runs: Vec<RunView>, cx: &mut Context<Self>) {
        let prev_len = self.runs.len();
        self.replica().add_history(runs);
        for run in &self.runs[prev_len..] {
            // What happened while heiko was closed is not news.
            self.run_ui.set_seen(&run.id, replies(run));
        }
        if self.current.is_none() {
            self.current = self.runs.first().map(|run| run.id.clone());
        }
        self.bump_runs_shape();
        cx.notify();
    }

    /// Feeds a run event to every run it belongs to: its own run, and
    /// the parent that lists it as a child.
    pub fn apply_event(&mut self, event: &RunEvent, cx: &mut Context<Self>) {
        self.watch_reasoning(event, cx);
        let out = self.replica().apply_event(event);
        if out.is_streaming_delta {
            if self.mirrored {
                for echoed in out.mirror_updates {
                    cx.emit(echoed);
                }
            }
            cx.notify();
            return;
        }
        if out.runs_shape_changed {
            self.bump_runs_shape();
        }
        if self.mirrored {
            for echoed in out.mirror_updates {
                cx.emit(echoed);
            }
        }
        if let Some(ev) = out.close_run {
            self.sync_next_model();
            cx.emit(ev);
        }
        if let Some(run) = out.preview_landing {
            self.preview_landing(&run, cx);
        }
        self.after_update(cx);
    }

    /// Applies an update to one run. Returns false if no run has that id.
    pub fn update_run(
        &mut self,
        run: &RunId,
        update: RunUpdate,
        cx: &mut Context<Self>,
    ) -> bool {
        // What a run streamed is the host's, for every interface.
        if let RunUpdate::Event(event) = update {
            self.apply_streamed(event, cx);
            return true;
        }
        let Some(view) = self.runs.iter_mut().find(|view| &view.id == run)
        else {
            return false;
        };
        view.update(update);
        self.after_update(cx);
        true
    }

    /// Plays scripted updates into a run, waiting before each one. For
    /// demos and for looking at the interface without an agent.
    pub fn replay(
        &mut self,
        run: RunId,
        steps: Vec<(Duration, RunUpdate)>,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_replay;
        self.next_replay = self.next_replay.wrapping_add(1);
        let task = cx.spawn(async move |this, cx| {
            for (wait, update) in steps {
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let applied = this.update(cx, |ws, cx| {
                    ws.update_run(&run, update, cx);
                });
                if applied.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |ws, _| {
                ws.replays.remove(&id);
            });
        });
        self.replays.insert(id, task);
    }

    /// Stops every replay that still plays: what it applied stays.
    pub fn stop_replays(&mut self) {
        self.replays.clear();
    }

    /// Shows the phone layout in a 390×844 frame, for previewing it on a
    /// desktop.
    /// Lays the workspace out at `width`×`height` pixels in the window's
    /// top-left corner, whatever the window's size.
    pub fn set_frame(
        &mut self,
        frame: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        self.frame = frame;
        cx.notify();
    }

    /// Keeps the workspace clear of the system's bars, as `bars` says
    /// at each frame they reach: a black band behind each, and the
    /// workspace between them.
    pub fn keep_clear_of_system_bars(
        &mut self,
        bars: impl Fn() -> SystemBars + 'static,
        cx: &mut Context<Self>,
    ) {
        self.system_bars = Some(std::rc::Rc::new(bars));
        cx.notify();
    }

    pub fn set_phone_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        self.phone_preview = on;
        cx.notify();
    }

    /// The current screen's name, for the title bar and the phone's
    /// header: a plugin's page names itself.
    pub(crate) fn route_title(&self) -> String {
        match &self.route {
            Route::Plugin {
                plugin,
                page,
                params,
            } => self
                // What the page's own head calls it, when it has one.
                .plugin_page_head()
                .map(|head| head.title)
                .or_else(|| self.plugin_page_title(plugin, page, params))
                .unwrap_or_else(|| page.clone()),
            Route::Setup(step @ SetupStep::Plugin { .. }) => self
                .plugin_setup_steps()
                .into_iter()
                .find(|(found, _)| found == step)
                .map_or_else(
                    || step.title().to_owned(),
                    |(_, view)| view.title,
                ),
            route => route.title().to_owned(),
        }
    }

    /// Whether the window has the phone's layout.
    pub fn compact(&self) -> bool {
        self.phone_preview || self.width / self.zoom < PHONE_MAX
    }
}
