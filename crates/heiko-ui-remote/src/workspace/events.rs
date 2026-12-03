//! HostUpdate application, run-event streaming, history loading, and frame sizing.

use std::time::Duration;

use gpui::Context;
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_crdt::{
    dot::{Hlc, HlcClock, ReplicaId},
    store::JoinSemilattice as _,
};

use super::{
    ClassAStamp,
    SystemBars,
    Workspace,
    WorkspaceEvent,
    fork::{inherited_items, replies},
};
use crate::{
    catalog::Catalog,
    class_a::{ClassAState, PersistedClassA, now_nanos},
    push::PushState,
    route::Route,
    setup::SetupStep,
    theme::PHONE_MAX,
    update::HostUpdate,
    view::{ChildKind, ChildRun, Ending, Origin, RunUpdate, RunView},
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

    /// Sets this device's stable CRDT replica identity (from persisted phone
    /// `Outbox` or host `crdt.cbor`), preserving any already-advanced HLC time.
    pub fn set_replica(&mut self, replica: ReplicaId) {
        let last = self.hlc.last();
        self.hlc =
            HlcClock::from_last(Hlc::new(last.millis, last.logical, replica));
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
    }

    pub fn crdt(&self) -> &ClassAState {
        &self.crdt
    }

    pub(crate) fn tick_hlc(&mut self) -> Hlc {
        let now = self.now();
        self.hlc.tick(now)
    }

    /// Projects the winning Class A CRDT values into the workspace's visible
    /// `ui_state`, `closed`, and `catalog.models.settings`.
    pub(crate) fn project_class_a(&mut self) {
        self.crdt.project_ui(&mut self.ui_state);
        self.crdt.project_closed(&mut self.closed);
        self.crdt.project_hidden(&mut self.catalog);
        self.crdt
            .project_model_settings(&mut self.catalog.models.settings);
        if !self.next_model_picked {
            self.next_model = self.catalog.models.default_for("coder");
        }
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
        let stamp = self.tick_hlc();
        let replica = self.hlc.replica();
        let delta = self.crdt.set_closed(&run, true, replica, stamp);
        self.project_class_a();
        self.bump_runs_shape();
        cx.emit(WorkspaceEvent::CloseRun {
            run,
            class_a: Some(ClassAStamp::new(stamp, Some(delta))),
        });
    }

    pub fn set_catalog(&mut self, catalog: Catalog, cx: &mut Context<Self>) {
        // The query box starts from the store's sample, until typed in.
        let typed = self.query.read(cx).text().to_owned();
        if typed.trim().is_empty() || typed == self.catalog.store.sample_query {
            let sample = catalog.store.sample_query.clone();
            self.query
                .update(cx, |input, cx| input.set_text(sample, cx));
        }
        self.closed.extend(catalog.closed_runs.iter().cloned());
        crate::plugins::know(&catalog.plugins);
        let signed_in = !self.catalog.pull_requests && catalog.pull_requests;
        self.catalog = catalog;
        // Re-project winning Class A CRDT state so a stale Catalog broadcast
        // never overwrites a newer local edit to `closed` or `models.settings`.
        self.project_class_a();
        self.catalog.settle_projects();
        self.restore_projects();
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
    pub fn push_run(&mut self, mut run: RunView, cx: &mut Context<Self>) {
        let id = run.id.clone();
        // A fork is the conversation up to its turn, then its own.
        if let Origin::Fork { from, turn } = &run.origin
            && let Some(parent) = self.run(from)
        {
            let inherited = inherited_items(parent, *turn);
            run.items.splice(0..0, inherited);
            run.turn = run.turn.max(*turn);
        }
        if let Origin::Fork { from, .. } = &run.origin
            && let Some(parent) =
                self.runs.iter_mut().find(|view| &view.id == from)
        {
            parent
                .children
                .push(ChildRun::of(&run, ChildKind::Fork, None));
        }
        self.runs.insert(0, run);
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
            HostUpdate::Reasoned {
                run,
                secs,
                answered,
            } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| view.id == run)
                {
                    view.reasoned(secs, answered);
                }
                cx.notify();
            }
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
            HostUpdate::Pushed { repo, result } => {
                self.pushed(&repo, result, cx)
            }
            HostUpdate::LandingPreview { run, preview } => {
                self.set_landing_preview(&run, preview, cx)
            }
            HostUpdate::Forecast { run, forecast } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| view.id == run)
                {
                    view.forecast = forecast;
                }
                cx.notify();
            }
            HostUpdate::Landed { run, landing } => {
                self.landed(&run, landing, cx)
            }
            HostUpdate::LandedIn { run, repo, landing } => {
                self.landed_in(&run, &repo, landing, cx)
            }
            HostUpdate::RepoForecast {
                run,
                repo,
                added,
                removed,
                forecast,
            } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| view.id == run)
                {
                    let landing = view.landing_in(&repo);
                    landing.added = added;
                    landing.removed = removed;
                    landing.forecast = forecast;
                }
                cx.notify();
            }
            HostUpdate::RepositoryAsked { run, repo, reason } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| view.id == run)
                {
                    view.repo_ask = Some(crate::view::RepoAsk { repo, reason });
                }
                cx.notify();
            }
            HostUpdate::RepositoryAnswered { run, entered } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| view.id == run)
                {
                    view.repo_ask = None;
                    if let Some(repo) = entered {
                        view.enter(repo);
                    }
                }
                cx.notify();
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
            HostUpdate::BranchCode { main, fork, code } => {
                self.set_branch_code(&main, &fork, code, cx)
            }
            HostUpdate::Steered { run, text } => {
                // A message opens a closed conversation again unless a newer
                // `CloseRun` already won in the Class A CRDT.
                if self.crdt.is_closed(&run) != Some(true)
                    && self.closed.remove(&run)
                {
                    self.bump_runs_shape();
                }
                self.queued.entry(run).or_default().push(text);
                cx.notify();
            }
            HostUpdate::Resumed {
                run,
                prompt,
                model,
                pictures,
            } => self.resumed(&run, prompt, pictures, &model, cx),
            HostUpdate::Pictures { run, pictures } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| view.id == run)
                {
                    view.push_pictures(pictures);
                }
                cx.notify();
            }
            HostUpdate::Picture {
                picture,
                data,
                error,
            } => self.picture_came(&picture, data, error.as_deref(), cx),
            HostUpdate::ResumeFailed(run) => self.resume_failed(&run, cx),
            HostUpdate::PluginRecord { run, plugin, body }
            | HostUpdate::PluginFold { run, plugin, body } => {
                // Pluginless phones apply the computer's `PluginFolded`
                // instead of consulting the local plugin registry.
                if !self.draws_remote_views() {
                    if let Some(view) =
                        self.runs.iter_mut().find(|view| view.id == run)
                        && let Some((state, effects)) =
                            view.fold_collecting(&plugin, &body)
                        && self.mirrored
                    {
                        cx.emit(HostUpdate::PluginFolded {
                            run,
                            plugin,
                            state,
                            effects,
                        });
                    }
                    cx.notify();
                }
            }
            HostUpdate::PluginFolded {
                run,
                plugin,
                state,
                effects,
            } => {
                if self.draws_remote_views() {
                    if let Some(view) =
                        self.runs.iter_mut().find(|view| view.id == run)
                    {
                        view.apply_fold_effects(&plugin, state, &effects);
                    }
                    cx.notify();
                }
            }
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
            HostUpdate::RunIssue { run, issue } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| view.id == run)
                {
                    view.issue = Some(issue);
                    cx.notify();
                }
            }
            HostUpdate::Repo {
                project,
                repo,
                main,
            } => {
                let main = main.map(|main| {
                    let id = main.id.clone();
                    self.add_history(vec![*main], cx);
                    id
                });
                self.add_repo(project, *repo, cx);
                // Waiting on a new run with no chat open, the person
                // talks to the repository's main next, not to a chat
                // forked from it.
                let waiting = self.route == Route::NewRun;
                if let Some(main) = main.filter(|_| waiting) {
                    self.navigate(Route::Run(main), cx);
                }
            }
            HostUpdate::Setup(update) => self.update_setup(update, cx),
            HostUpdate::Snapshot(synced) => {
                self.restore(*synced, cx);
                self.ask_views_again();
            }
            HostUpdate::Ui(event) => {
                self.ui_state.apply(&event);
                cx.notify();
            }
            HostUpdate::UiState(state) => {
                self.ui_state = state;
                self.project_class_a();
                cx.notify();
            }
            HostUpdate::ClassADelta(delta) => {
                if let Some(max) = delta.max_hlc() {
                    let now = self.now();
                    self.hlc.receive(max, now);
                }
                let closed_changed = !delta.closed.is_empty();
                self.crdt.join(*delta);
                self.project_class_a();
                self.sync_composer_draft(cx);
                if closed_changed {
                    self.bump_runs_shape();
                }
                cx.notify();
            }
            HostUpdate::BranchKept(run) => {
                self.kept_branch = Some(run);
                cx.notify();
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

    /// Shows `runs` in place of the ones shown, as a host that
    /// reconnected has them; the screen stays if its run is still there.
    pub(super) fn replace_runs(
        &mut self,
        runs: Vec<RunView>,
        cx: &mut Context<Self>,
    ) {
        self.runs = runs;
        let live: std::collections::HashSet<&RunId> =
            self.runs.iter().map(|run| &run.id).collect();
        self.seen.retain(|id, _| live.contains(id));
        self.run_models.retain(|id, _| live.contains(id));
        self.pane_open.retain(|id| live.contains(id));
        self.pane_seen.retain(|id, _| live.contains(id));
        self.open_notes.retain(|(id, _)| live.contains(id));
        self.open_cards.retain(|id, _| live.contains(id));
        self.whole_cards.retain(|id, _| live.contains(id));
        self.stretch_folds.retain(|id, _| live.contains(id));
        self.landings.retain(|id, _| live.contains(id));
        self.pull_requests.retain(|id, _| live.contains(id));
        self.asked.retain(|id, _| live.contains(id));
        self.proposed.retain(|id| live.contains(id));
        self.folded.retain(|id| live.contains(id));
        self.branch_code
            .retain(|(a, b), _| live.contains(a) && live.contains(b));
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
        for run in runs {
            if self.run(&run.id).is_none() {
                // What happened while heiko was closed is not news.
                self.seen.insert(run.id.clone(), replies(&run));
                self.runs.push(run);
            }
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
        if Self::is_streaming_delta(event) {
            let fold_plugins = !self.draws_remote_views();
            let mut folded = Vec::new();
            for run in &mut self.runs {
                if let Some((plugin, state, effects)) =
                    run.apply_with_plugins(event, fold_plugins)
                {
                    folded.push((run.id.clone(), plugin, state, effects));
                }
            }
            if self.mirrored {
                for (run, plugin, state, effects) in folded {
                    cx.emit(HostUpdate::PluginFolded {
                        run,
                        plugin,
                        state,
                        effects,
                    });
                }
            }
            cx.notify();
            return;
        }
        if matches!(
            event,
            RunEvent::RunStart { .. }
                | RunEvent::RunEnd { .. }
                | RunEvent::TurnStart { .. }
        ) {
            self.bump_runs_shape();
        }
        let mut child_title: Option<(RunId, String)> = None;
        // A sub-agent is a chat of its own (ADR 0009), started on the
        // task its parent's call handed it.
        if let RunEvent::RunStart {
            run,
            parent: Some(parent),
            agent,
            call,
        } = event
            && self.run(run).is_none()
            && let Some(view) = self.run(parent)
        {
            // The call may be the model's or one a tool made, such as a
            // codemode script's.
            let spawn_args = call
                .as_deref()
                .and_then(|call| view.call(call))
                .filter(|(tool, _)| *tool == heiko_ui_plugin::vcs::SPAWN)
                .map(|(_, args)| args);
            let task = spawn_args
                .and_then(|args| args.get("task")?.as_str())
                .map(str::to_owned)
                .unwrap_or_default();
            let explicit_title = spawn_args
                .and_then(|args| args.get("title")?.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let plain = crate::titles::placeholder_plain(&task);
            let title = if let Some(explicit) = explicit_title {
                explicit
            } else if self.draws_remote_views() {
                plain.clone()
            } else {
                crate::titles::placeholder(&task)
            };
            let mut child = RunView::new(
                run.clone(),
                title.clone(),
                agent.to_string(),
                view.model.clone(),
            )
            .in_run_of(view)
            .with_origin(Origin::SubAgent {
                parent: parent.clone(),
            });
            // A sub-agent works on its caller's issue (ADR 0075).
            child.issue = view.issue.clone();
            child.update(RunUpdate::User(task));
            // Newest first, as the sidebar lists a run's children.
            self.runs.insert(0, child);
            if !self.draws_remote_views() && title != plain {
                child_title = Some((run.clone(), title));
            }
        }
        let fold_plugins = !self.draws_remote_views();
        let mut folded = Vec::new();
        for run in &mut self.runs {
            if let Some((plugin, state, effects)) =
                run.apply_with_plugins(event, fold_plugins)
            {
                folded.push((run.id.clone(), plugin, state, effects));
            }
        }
        if let Some((run, title)) = child_title {
            self.apply(HostUpdate::Titled { run, title }, cx);
        }
        if self.mirrored {
            for (run, plugin, state, effects) in folded {
                cx.emit(HostUpdate::PluginFolded {
                    run,
                    plugin,
                    state,
                    effects,
                });
            }
        }
        // A main chat's new run puts away the card of its last push.
        if let RunEvent::RunStart { run, .. } = event
            && let Some(repo) = self.main_repo(run).map(str::to_owned)
        {
            self.pushes.retain(|pushing, state| {
                *pushing != repo || matches!(state, PushState::Pushing { .. })
            });
        }
        // A fork that finishes waits in its parent's chat, to land or
        // be dropped.
        if let RunEvent::RunEnd { run, .. } = event
            && let Some(Origin::Fork { from, .. }) =
                self.run(run).map(|view| view.origin.clone())
            && let Some(parent) =
                self.runs.iter_mut().find(|view| view.id == from)
        {
            parent.fork_finished(run);
        }
        // A sub-agent that failed or was stopped was dropped: its chat
        // closes. One that finished stays until its work lands.
        if let RunEvent::RunEnd { run, stop, .. } = event
            && matches!(stop, StopReason::Cancelled | StopReason::Error(_))
            && self.run(run).is_some_and(|view| {
                matches!(view.origin, Origin::SubAgent { .. })
            })
        {
            if let Some(view) =
                self.runs.iter_mut().find(|view| view.id == *run)
            {
                view.ending = Some(Ending::Dropped);
            }
            if self.draws_remote_views() {
                if self.crdt.is_closed(run) != Some(false) {
                    self.closed.insert(run.clone());
                }
            } else if self.closed.insert(run.clone()) {
                self.emit_close_run(run.clone(), cx);
            }
        }
        // What it did not read, the host sends again if the run stopped
        // on its own, as a message that resumes it.
        if let RunEvent::RunEnd { run, .. } = event {
            self.queued.remove(run);
        }
        match event {
            // The run read one message it was steered with: it is in the
            // transcript now.
            RunEvent::Steered { run, text } => {
                if let Some(queued) = self.queued.get_mut(run)
                    && let Some(at) = queued.iter().position(|q| q == text)
                {
                    queued.remove(at);
                    if queued.is_empty() {
                        self.queued.remove(run);
                    }
                }
            }
            RunEvent::RunStart { run, .. } => {
                self.resuming.remove(run);
            }
            // Top-level or nested, at any depth: a script's `vcs_land`
            // proposes as the model's does. A set, so a nested call and
            // the call that made it propose once.
            RunEvent::ToolEnd { run, call_id, .. }
                if self
                    .run(run)
                    .is_some_and(|view| view.proposes_landing(call_id)) =>
            {
                self.proposed.insert(run.clone());
            }
            // A run that proposed its landing stopped: its landing card
            // opens for the person to confirm (ADR 0014). Cancelled or
            // failed, its proposal goes with it: resumed, it proposes
            // again or lands nothing. The proposal is removed first, so
            // it goes whichever way the run ended.
            RunEvent::RunEnd { run, stop, .. }
                if self.proposed.remove(run)
                    && *stop == StopReason::Stop
                    && !self.draws_remote_views() =>
            {
                self.preview_landing(run, cx);
            }
            _ => {}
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
