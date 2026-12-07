//! What every interface of one heiko must show alike: the computer's
//! window and each phone (decision 0013). The rest of a workspace is
//! the device's own: where it is, what is typed, what is open.

use std::collections::{HashMap, HashSet};

use gpui::Context;
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_crdt::{dot::HlcClock, store::JoinSemilattice as _};
use heiko_ui_plugin::vcs::Landing;
use serde::{Deserialize, Serialize};

use super::{
    ClassAStamp,
    RunFlows,
    Workspace,
    WorkspaceEvent,
    fork::inherited_items,
    pull_request::MAX_BRANCH_CODE,
};
use crate::{
    catalog::{Catalog, Project, Repo},
    class_a::ClassAState,
    models::ModelChoice,
    pull_request::{PrState, PullRequest},
    queue::{MainConflicts, Waiting},
    update::HostUpdate,
    view::{
        ChildKind,
        ChildRun,
        CodeState,
        Ending,
        Item,
        LandedCard,
        LandingRecord,
        Origin,
        Picture,
        RunStatus,
        RunUpdate,
        RunView,
    },
};

/// Role of a replica applying [`HostUpdate`]s and [`RunEvent`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaRole {
    /// Host computer (`Workspace` on desktop or `HeadlessState` in `heiko serve`):
    /// folds plugin reports/records via the local UI plugin registry and mints
    /// host-side Class A CRDT transitions (`CloseRun`, `show_project`).
    Computer,
    /// Remote-view phone (`Workspace` with `draws_remote_views()`): applies
    /// pre-folded [`HostUpdate::PluginFolded`] and joins Class A deltas from
    /// the computer without minting duplicate local CRDT transitions.
    Phone,
}

/// Follow-up messages and structural change metadata produced by
/// [`Synced::apply_update`].
#[derive(Debug, Default)]
pub struct AppliedUpdate {
    /// Derived [`HostUpdate`]s (`PluginFolded`, `Titled`, `ClassADelta`) to
    /// broadcast to mirrored phones after the original update.
    pub mirror_updates: Vec<HostUpdate>,
    /// Causal `WorkspaceEvent::CloseRun` minted on [`ReplicaRole::Computer`]
    /// when a child run closes on land, drop, recovery, or failed sub-agent end.
    pub close_run: Option<WorkspaceEvent>,
    /// Whether the structural run list or closed set changed.
    pub runs_shape_changed: bool,
}

/// Follow-up messages and structural change metadata produced by
/// [`Synced::apply_event`].
#[derive(Debug, Default)]
pub struct AppliedEvent {
    /// Derived [`HostUpdate`]s (`Titled`, `PluginFolded`) to broadcast to
    /// mirrored phones after the streamed event.
    pub mirror_updates: Vec<HostUpdate>,
    /// Causal `WorkspaceEvent::CloseRun` minted on [`ReplicaRole::Computer`]
    /// when a sub-agent fails or is cancelled.
    pub close_run: Option<WorkspaceEvent>,
    /// Run whose `vcs_land` proposal stopped cleanly on [`ReplicaRole::Computer`]
    /// and should open a landing preview card on desktop.
    pub preview_landing: Option<RunId>,
    /// Whether `event` was a pure streaming delta (`TextDelta`, `ThinkingDelta`,
    /// `ToolCallDelta`).
    pub is_streaming_delta: bool,
    /// Whether the structural run list or closed set changed.
    pub runs_shape_changed: bool,
}

/// The part of a [`Workspace`] the host's updates decide. Two
/// interfaces of one heiko that have had the same updates are equal here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    pub runs: Vec<RunView>,
    pub catalog: Catalog,
    pub queued: HashMap<RunId, Vec<String>>,
    pub resuming: HashMap<RunId, RunStatus>,
    pub closed: HashSet<RunId>,
    pub kept_branch: Option<RunId>,
    pub proposed: HashSet<RunId>,
    pub pull_requests: HashMap<RunId, PullRequest>,
    pub branch_code: HashMap<(RunId, RunId), CodeState>,
    pub query_result: Option<Result<heiko_store::Table, String>>,
    pub ui_state: heiko_ui_plugin::UiState,
    /// Class A causal delta-CRDT state (ADR 0072 Phase 3).
    #[serde(default)]
    pub crdt: ClassAState,
}

impl Synced {
    /// Authoritative GPUI-free [`HostUpdate`] reducer over [`Synced`],
    /// [`RunFlows`], and [`HlcClock`] for [`ReplicaRole::Computer`] (such as
    /// `heiko serve`).
    pub fn apply_update(
        &mut self,
        flows: &mut RunFlows,
        hlc: &mut HlcClock,
        now: u64,
        update: &HostUpdate,
    ) -> AppliedUpdate {
        let is_streaming_delta = matches!(
            update,
            HostUpdate::Event(event) if Workspace::is_streaming_delta(event)
        );
        let out = Replica {
            runs: &mut self.runs,
            catalog: &mut self.catalog,
            flows,
            closed: &mut self.closed,
            kept_branch: &mut self.kept_branch,
            proposed: &mut self.proposed,
            pull_requests: &mut self.pull_requests,
            branch_code: &mut self.branch_code,
            query_result: &mut self.query_result,
            ui_state: &mut self.ui_state,
            crdt: &mut self.crdt,
            hlc,
            now,
            role: ReplicaRole::Computer,
        }
        .apply_update(update);
        if !is_streaming_delta {
            let (queued, resuming) = flows.to_synced_maps();
            self.queued = queued;
            self.resuming = resuming;
        }
        out
    }

    /// Authoritative GPUI-free [`RunEvent`] reducer over [`Synced`],
    /// [`RunFlows`], and [`HlcClock`] for [`ReplicaRole::Computer`] (such as
    /// `heiko serve`).
    pub fn apply_event(
        &mut self,
        flows: &mut RunFlows,
        hlc: &mut HlcClock,
        now: u64,
        event: &RunEvent,
    ) -> AppliedEvent {
        let out = Replica {
            runs: &mut self.runs,
            catalog: &mut self.catalog,
            flows,
            closed: &mut self.closed,
            kept_branch: &mut self.kept_branch,
            proposed: &mut self.proposed,
            pull_requests: &mut self.pull_requests,
            branch_code: &mut self.branch_code,
            query_result: &mut self.query_result,
            ui_state: &mut self.ui_state,
            crdt: &mut self.crdt,
            hlc,
            now,
            role: ReplicaRole::Computer,
        }
        .apply_event(event);
        if !out.is_streaming_delta {
            let (queued, resuming) = flows.to_synced_maps();
            self.queued = queued;
            self.resuming = resuming;
        }
        out
    }
}

/// Borrowed, GPUI-free view over the replicated core shared by [`Workspace`]
/// and [`Synced`].
pub(crate) struct Replica<'a> {
    pub runs: &'a mut Vec<RunView>,
    pub catalog: &'a mut Catalog,
    pub flows: &'a mut RunFlows,
    pub closed: &'a mut HashSet<RunId>,
    pub kept_branch: &'a mut Option<RunId>,
    pub proposed: &'a mut HashSet<RunId>,
    pub pull_requests: &'a mut HashMap<RunId, PullRequest>,
    pub branch_code: &'a mut HashMap<(RunId, RunId), CodeState>,
    pub query_result: &'a mut Option<Result<heiko_store::Table, String>>,
    pub ui_state: &'a mut heiko_ui_plugin::UiState,
    pub crdt: &'a mut ClassAState,
    pub hlc: &'a mut HlcClock,
    pub now: u64,
    pub role: ReplicaRole,
}

impl Replica<'_> {
    pub(crate) fn project_class_a(&mut self) {
        self.crdt.project_ui(self.ui_state);
        self.crdt.project_closed(self.closed);
        self.crdt.project_hidden(self.catalog);
        self.crdt
            .project_model_settings(&mut self.catalog.models.settings);
    }

    pub(crate) fn stamp_close_run(&mut self, run: RunId) -> WorkspaceEvent {
        let stamp = self.hlc.tick(self.now);
        let replica = self.hlc.replica();
        let delta = self.crdt.set_closed(&run, true, replica, stamp);
        self.project_class_a();
        WorkspaceEvent::CloseRun {
            run,
            class_a: Some(ClassAStamp::new(stamp, Some(delta))),
        }
    }

    fn close_ended_child(&mut self, run: &RunId) -> Option<WorkspaceEvent> {
        match self.role {
            ReplicaRole::Phone => {
                if self.crdt.is_closed(run) != Some(false) {
                    self.closed.insert(run.clone());
                }
                None
            }
            ReplicaRole::Computer => {
                self.closed.insert(run.clone());
                Some(self.stamp_close_run(run.clone()))
            }
        }
    }

    pub(crate) fn push_run(&mut self, mut run: RunView) {
        if let Origin::Fork { from, turn } = &run.origin
            && let Some(parent) = self.runs.iter().find(|r| &r.id == from)
            && !run.items.iter().any(
                |item| matches!(item, Item::TurnEnd { turn: t } if t == turn),
            )
        {
            let inherited = inherited_items(parent, *turn);
            run.items.splice(0..0, inherited);
            run.turn = run.turn.max(*turn);
        }
        if let Origin::Fork { from, .. } = &run.origin
            && let Some(parent) =
                self.runs.iter_mut().find(|view| &view.id == from)
            && !parent.children.iter().any(|c| c.id == run.id)
        {
            parent
                .children
                .push(ChildRun::of(&run, ChildKind::Fork, None));
        }
        self.runs.retain(|r| r.id != run.id);
        self.runs.insert(0, run);
    }

    pub(crate) fn add_history(&mut self, runs: Vec<RunView>) {
        for run in runs {
            if !self.runs.iter().any(|r| r.id == run.id) {
                self.runs.push(run);
            }
        }
    }

    pub(crate) fn set_catalog(&mut self, catalog: Catalog) {
        self.closed.extend(catalog.closed_runs.iter().cloned());
        crate::plugins::know(&catalog.plugins);
        *self.catalog = catalog;
        self.catalog.settle_projects();
        self.project_class_a();
    }

    pub(crate) fn replace_runs(&mut self, runs: Vec<RunView>) {
        *self.runs = runs;
        let live: HashSet<&RunId> =
            self.runs.iter().map(|run| &run.id).collect();
        self.pull_requests.retain(|id, _| live.contains(id));
        self.proposed.retain(|id| live.contains(id));
        self.branch_code
            .retain(|(a, b), _| live.contains(a) && live.contains(b));
    }

    pub(crate) fn restore(&mut self, synced: Synced) {
        let Synced {
            runs,
            catalog,
            queued,
            resuming,
            closed,
            kept_branch,
            proposed,
            pull_requests,
            branch_code,
            query_result,
            ui_state,
            crdt,
        } = synced;
        if let Some(max) = crdt.max_hlc() {
            self.hlc.receive(max, self.now);
        }
        self.crdt.join(crdt);
        crate::plugins::know(&catalog.plugins);
        *self.catalog = catalog;
        self.catalog.settle_projects();
        *self.flows = RunFlows::from_synced_maps(queued, resuming);
        *self.closed = closed;
        *self.kept_branch = kept_branch;
        *self.proposed = proposed;
        *self.pull_requests = pull_requests;
        *self.branch_code = branch_code;
        *self.query_result = query_result;
        *self.ui_state = ui_state;
        self.project_class_a();
        self.replace_runs(runs);
    }

    pub(crate) fn add_repo(
        &mut self,
        project: Project,
        repo: Repo,
    ) -> Option<ClassAState> {
        let id = project.id.clone();
        let delta = if !project.hidden && self.role == ReplicaRole::Computer {
            Some(self.crdt.show_project(id.as_str()))
        } else {
            None
        };
        match self.catalog.project_mut(&id) {
            Some(listed) => *listed = project,
            None => self.catalog.projects.push(project),
        }
        let name = repo.name.clone();
        match self.catalog.repo_mut(&name) {
            Some(listed) => *listed = repo,
            None => self.catalog.repos.push(repo),
        }
        self.catalog.settle_projects();
        delta
    }

    pub(crate) fn heiko_starts(
        &mut self,
        run: &RunId,
        prompt: Option<String>,
    ) -> bool {
        let Some(at) = self.runs.iter().position(|view| &view.id == run) else {
            return false;
        };
        let mut view = self.runs.remove(at);
        if self.crdt.is_closed(run) != Some(true) {
            self.closed.remove(run);
        }
        self.flows.start_resuming(run.clone(), view.status.clone());
        view.items.extend(prompt.map(Item::Heiko));
        view.status = RunStatus::Planning;
        self.runs.insert(0, view);
        true
    }

    pub(crate) fn call_ended(
        &mut self,
        run: &RunId,
        ended: &heiko_ui_plugin::LaterEnd,
        text: Option<String>,
        turn: bool,
    ) -> bool {
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.call_ended(ended, text.filter(|_| !turn));
        }
        if turn {
            self.heiko_starts(run, None)
        } else {
            false
        }
    }

    pub(crate) fn resumed(
        &mut self,
        run: &RunId,
        prompt: String,
        pictures: Vec<Picture>,
        model: &ModelChoice,
    ) -> bool {
        let Some(at) = self.runs.iter().position(|view| &view.id == run) else {
            return false;
        };
        let mut view = self.runs.remove(at);
        view.switch_model(&model.model, model.effort.label());
        if self.crdt.is_closed(run) != Some(true) {
            self.closed.remove(run);
        }
        self.flows.start_resuming(run.clone(), view.status.clone());
        view.push_user(prompt);
        view.push_pictures(pictures);
        view.status = RunStatus::Planning;
        self.runs.insert(0, view);
        true
    }

    pub(crate) fn resume_failed(&mut self, run: &RunId) -> bool {
        let Some(status) = self.flows.resume_failed(run) else {
            return false;
        };
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.status = status;
            if matches!(view.items.last(), Some(Item::Pictures(_))) {
                view.items.pop();
            }
            if matches!(view.items.last(), Some(Item::User(_) | Item::Heiko(_)))
            {
                view.items.pop();
            }
        }
        true
    }

    pub(crate) fn steer(&mut self, run: RunId, text: String) -> bool {
        let reopened =
            self.crdt.is_closed(&run) != Some(true) && self.closed.remove(&run);
        self.flows.steer(run, text);
        reopened
    }

    pub(crate) fn retitle(&mut self, run: &RunId, title: &str) {
        for view in self.runs.iter_mut() {
            if &view.id == run {
                view.title = title.to_owned();
            }
            for child in &mut view.children {
                if &child.id == run {
                    child.title = title.to_owned();
                }
            }
        }
    }

    pub(crate) fn set_branch_code(
        &mut self,
        main: &RunId,
        fork: &RunId,
        code: CodeState,
    ) {
        let key = (main.clone(), fork.clone());
        while self.branch_code.len() >= MAX_BRANCH_CODE
            && !self.branch_code.contains_key(&key)
        {
            let Some(victim) = self
                .branch_code
                .keys()
                .filter(|k| *k != &key)
                .min()
                .cloned()
            else {
                break;
            };
            self.branch_code.remove(&victim);
        }
        self.branch_code.insert(key, code);
    }

    pub(crate) fn set_pull_request(&mut self, run: &RunId, pr: PullRequest) {
        self.pull_requests.insert(run.clone(), pr);
    }

    pub(crate) fn set_pull_request_state(
        &mut self,
        run: &RunId,
        state: PrState,
    ) -> bool {
        if let Some(pr) = self.pull_requests.get_mut(run) {
            pr.state = state;
            true
        } else {
            false
        }
    }

    pub(crate) fn set_pull_request_merged(&mut self, run: &RunId, prs: usize) {
        if let Some(pr) = self.pull_requests.get_mut(run) {
            if let Some((number, url)) = pr.state.number_and_url() {
                let url = url.to_owned();
                pr.state = PrState::Merged { number, url };
            }
            for sibling in &mut pr.siblings {
                if let Some((number, url)) = sibling.state.number_and_url() {
                    let url = url.to_owned();
                    sibling.state = PrState::Merged { number, url };
                }
            }
        }
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.ending = Some(Ending::Merged { prs });
        }
    }

    pub(crate) fn landed_err(&mut self, run: &RunId, error: String) -> bool {
        let Some(home) = self
            .runs
            .iter()
            .find(|view| &view.id == run && view.repos.len() > 1)
            .and_then(|view| view.repos.first().cloned())
        else {
            return false;
        };
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.settle_landings();
            view.landing_in(&home).failed = Some(error);
        }
        true
    }

    pub(crate) fn landed_ok(
        &mut self,
        run: &RunId,
        landing: Landing,
    ) -> Option<(Option<RunId>, Option<WorkspaceEvent>)> {
        let child = self.runs.iter().find(|r| &r.id == run)?;
        let parent = child.origin.parent().cloned();
        let card = LandedCard::from_record(LandingRecord {
            from: run.0.to_string(),
            title: child.title.clone(),
            landing,
            recovered: false,
            kept: false,
            repo: None,
        });
        let changes = card.changes.len();
        if let Some(parent) = &parent
            && let Some(view) =
                self.runs.iter_mut().find(|view| &view.id == parent)
        {
            view.items.retain(
                |item| !matches!(item, Item::ForkReady { fork } if fork == run),
            );
            view.items.push(Item::Landed(card));
        }
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.landed_everywhere_now();
            view.ending = Some(Ending::Landed {
                on: parent.clone().unwrap_or_else(|| run.clone()),
                changes,
            });
        }
        let close_run = self.close_ended_child(run);
        Some((parent, close_run))
    }

    pub(crate) fn landing_finished(
        &mut self,
        record: LandingRecord,
    ) -> Option<WorkspaceEvent> {
        let run = RunId(record.from.as_str().into());
        let parent = self
            .runs
            .iter()
            .find(|r| r.id == run)
            .and_then(|child| child.origin.parent().cloned())?;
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
        if let Some(view) = self.runs.iter_mut().find(|view| view.id == run) {
            view.landed_everywhere_now();
            view.ending = Some(Ending::Landed {
                on: parent,
                changes,
            });
        }
        self.close_ended_child(&run)
    }

    pub(crate) fn landed_itself(&mut self, record: LandingRecord) {
        let run = RunId(record.from.as_str().into());
        let Some(parent) = self
            .runs
            .iter()
            .find(|r| r.id == run)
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
    }

    pub(crate) fn dropped_ok(
        &mut self,
        run: &RunId,
    ) -> (Option<RunId>, Option<WorkspaceEvent>) {
        let parent = self
            .runs
            .iter()
            .find(|r| &r.id == run)
            .and_then(|child| child.origin.parent().cloned());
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
        let close_run = self.close_ended_child(run);
        (parent, close_run)
    }

    pub(crate) fn set_landing_queue(
        &mut self,
        main: &RunId,
        queue: Vec<Waiting>,
        conflicts: Option<MainConflicts>,
    ) {
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == main) {
            view.landing_queue = queue;
            view.main_conflicts = conflicts;
        }
    }

    pub(crate) fn set_query_result(
        &mut self,
        result: Result<heiko_store::Table, String>,
    ) {
        *self.query_result = Some(result);
    }

    pub(crate) fn apply_update(
        &mut self,
        update: &HostUpdate,
    ) -> AppliedUpdate {
        let mut out = AppliedUpdate::default();
        match update {
            HostUpdate::Event(event) => {
                let ev_out = self.apply_event(event);
                out.mirror_updates = ev_out.mirror_updates;
                out.close_run = ev_out.close_run;
                out.runs_shape_changed = ev_out.runs_shape_changed;
            }
            HostUpdate::Reasoned {
                run,
                secs,
                answered,
            } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| &view.id == run)
                {
                    view.reasoned(*secs, *answered);
                }
            }
            HostUpdate::History(runs) => {
                self.add_history(runs.clone());
                out.runs_shape_changed = true;
            }
            HostUpdate::Run(run) => {
                self.push_run((**run).clone());
                out.runs_shape_changed = true;
            }
            HostUpdate::Catalog(catalog) => {
                self.set_catalog((**catalog).clone());
                out.runs_shape_changed = true;
            }
            HostUpdate::QueryResult(result) => {
                self.set_query_result(result.clone());
            }
            HostUpdate::PullRequest { run, pr } => {
                self.set_pull_request(run, (**pr).clone());
            }
            HostUpdate::PullRequestState { run, state } => {
                self.set_pull_request_state(run, state.clone());
            }
            HostUpdate::PullRequestMerged { run, prs } => {
                self.set_pull_request_merged(run, *prs);
            }
            HostUpdate::Forecast { run, forecast } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| &view.id == run)
                {
                    view.forecast = forecast.clone();
                }
            }
            HostUpdate::Landed {
                run,
                landing: Ok(landing),
            } => {
                if let Some((_, close_run)) =
                    self.landed_ok(run, landing.clone())
                {
                    out.close_run = close_run;
                    out.runs_shape_changed = true;
                }
            }
            HostUpdate::Landed {
                run,
                landing: Err(error),
            } => {
                self.landed_err(run, error.clone());
            }
            HostUpdate::RepoForecast {
                run,
                repo,
                added,
                removed,
                forecast,
            } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| &view.id == run)
                {
                    let landing = view.landing_in(repo);
                    landing.added = *added;
                    landing.removed = *removed;
                    landing.forecast = forecast.clone();
                }
            }
            HostUpdate::Dropped {
                run,
                result: Ok(()),
            } => {
                let (_, close_run) = self.dropped_ok(run);
                out.close_run = close_run;
                out.runs_shape_changed = true;
            }
            HostUpdate::LandingQueue {
                main,
                queue,
                conflicts,
            } => {
                self.set_landing_queue(main, queue.clone(), conflicts.clone());
            }
            HostUpdate::LandingFinished(record) => {
                if let Some(close_run) = self.landing_finished(record.clone()) {
                    out.close_run = Some(close_run);
                }
                out.runs_shape_changed = true;
            }
            HostUpdate::LandedItself(record) => {
                self.landed_itself(record.clone());
            }
            HostUpdate::HeikoTurn { run, prompt } => {
                if self.heiko_starts(run, Some(prompt.clone())) {
                    out.runs_shape_changed = true;
                }
            }
            HostUpdate::CallEnded {
                run,
                ended,
                text,
                turn,
            } => {
                if self.call_ended(run, ended, text.clone(), *turn) {
                    out.runs_shape_changed = true;
                }
            }
            HostUpdate::BranchCode { main, fork, code } => {
                self.set_branch_code(main, fork, code.clone());
            }
            HostUpdate::Steered { run, text } => {
                if self.steer(run.clone(), text.clone()) {
                    out.runs_shape_changed = true;
                }
            }
            HostUpdate::Resumed {
                run,
                prompt,
                model,
                pictures,
            } => {
                if self.resumed(run, prompt.clone(), pictures.clone(), model) {
                    out.runs_shape_changed = true;
                }
            }
            HostUpdate::Pictures { run, pictures } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| &view.id == run)
                {
                    view.push_pictures(pictures.clone());
                }
            }
            HostUpdate::ResumeFailed(run) => {
                self.resume_failed(run);
            }
            HostUpdate::PluginRecord { run, plugin, body }
            | HostUpdate::PluginFold { run, plugin, body } => {
                if self.role == ReplicaRole::Computer
                    && let Some(view) =
                        self.runs.iter_mut().find(|view| &view.id == run)
                    && let Some((state, effects)) =
                        view.fold_collecting(plugin, body)
                {
                    out.mirror_updates.push(HostUpdate::PluginFolded {
                        run: run.clone(),
                        plugin: plugin.clone(),
                        state,
                        effects,
                    });
                }
            }
            HostUpdate::PluginFolded {
                run,
                plugin,
                state,
                effects,
            } => {
                if self.role == ReplicaRole::Phone
                    && let Some(view) =
                        self.runs.iter_mut().find(|view| &view.id == run)
                {
                    view.apply_fold_effects(plugin, state.clone(), effects);
                }
            }
            HostUpdate::Titled { run, title } => {
                self.retitle(run, title);
            }
            HostUpdate::Repo { project, repo } => {
                if let Some(delta) =
                    self.add_repo(project.clone(), (**repo).clone())
                {
                    out.mirror_updates
                        .push(HostUpdate::ClassADelta(Box::new(delta)));
                }
            }
            HostUpdate::Snapshot(synced) => {
                self.restore((**synced).clone());
                out.runs_shape_changed = true;
            }
            HostUpdate::Ui(event) => {
                self.ui_state.apply(event);
            }
            HostUpdate::UiState(state) => {
                *self.ui_state = state.clone();
                self.project_class_a();
            }
            HostUpdate::ClassADelta(delta) => {
                if let Some(max) = delta.max_hlc() {
                    self.hlc.receive(max, self.now);
                }
                out.runs_shape_changed = !delta.closed.is_empty();
                self.crdt.join((**delta).clone());
                self.project_class_a();
            }
            HostUpdate::BranchKept(run) => {
                *self.kept_branch = Some(run.clone());
            }
            HostUpdate::Alert { .. }
            | HostUpdate::Stopped(_)
            | HostUpdate::LandingPreview { .. }
            | HostUpdate::Dropped { result: Err(_), .. }
            | HostUpdate::Picture { .. }
            | HostUpdate::Views { .. }
            | HostUpdate::Called { .. }
            | HostUpdate::PluginFetched { .. }
            | HostUpdate::PluginReply { .. }
            | HostUpdate::Setup(_)
            | HostUpdate::MerkleReply { .. }
            | HostUpdate::MerklePut { .. }
            | HostUpdate::RootHeartbeat(..) => {}
        }
        out
    }

    pub(crate) fn apply_event(&mut self, event: &RunEvent) -> AppliedEvent {
        let mut out = AppliedEvent::default();
        let fold_plugins = self.role == ReplicaRole::Computer;
        if Workspace::is_streaming_delta(event) {
            out.is_streaming_delta = true;
            for run in self.runs.iter_mut() {
                if let Some((plugin, state, effects)) =
                    run.apply_with_plugins(event, fold_plugins)
                {
                    out.mirror_updates.push(HostUpdate::PluginFolded {
                        run: run.id.clone(),
                        plugin,
                        state,
                        effects,
                    });
                }
            }
            return out;
        }
        if matches!(
            event,
            RunEvent::RunStart { .. }
                | RunEvent::RunEnd { .. }
                | RunEvent::TurnStart { .. }
        ) {
            out.runs_shape_changed = true;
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
            && !self.runs.iter().any(|r| &r.id == run)
            && let Some(view) = self.runs.iter().find(|r| &r.id == parent)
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
            } else if self.role == ReplicaRole::Phone {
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
            if self.role == ReplicaRole::Computer && title != plain {
                child_title = Some((run.clone(), title));
            }
        }
        let mut folded = Vec::new();
        for run in self.runs.iter_mut() {
            if let Some((plugin, state, effects)) =
                run.apply_with_plugins(event, fold_plugins)
            {
                folded.push(HostUpdate::PluginFolded {
                    run: run.id.clone(),
                    plugin,
                    state,
                    effects,
                });
            }
        }
        if let Some((run, title)) = child_title {
            self.retitle(&run, &title);
            out.mirror_updates.push(HostUpdate::Titled { run, title });
        }
        out.mirror_updates.extend(folded);

        // A fork that finishes waits in its parent's chat, to land or
        // be dropped.
        if let RunEvent::RunEnd { run, .. } = event
            && let Some(Origin::Fork { from, .. }) = self
                .runs
                .iter()
                .find(|r| &r.id == run)
                .map(|view| view.origin.clone())
            && let Some(parent) =
                self.runs.iter_mut().find(|view| view.id == from)
        {
            parent.fork_finished(run);
        }
        // A sub-agent that failed or was stopped was dropped: its chat
        // closes. One that finished stays until its work lands.
        if let RunEvent::RunEnd { run, stop, .. } = event
            && matches!(stop, StopReason::Cancelled | StopReason::Error(_))
            && self.runs.iter().any(|view| {
                &view.id == run
                    && matches!(view.origin, Origin::SubAgent { .. })
            })
        {
            if let Some(view) =
                self.runs.iter_mut().find(|view| view.id == *run)
            {
                view.ending = Some(Ending::Dropped);
            }
            match self.role {
                ReplicaRole::Phone => {
                    if self.crdt.is_closed(run) != Some(false) {
                        self.closed.insert(run.clone());
                    }
                }
                ReplicaRole::Computer => {
                    if self.closed.insert(run.clone()) {
                        out.close_run = Some(self.stamp_close_run(run.clone()));
                        out.runs_shape_changed = true;
                    }
                }
            }
        }
        // What it did not read, the host sends again if the run stopped
        // on its own, as a message that resumes it.
        if let RunEvent::RunEnd { run, .. } = event {
            self.flows.run_ended(run);
        }
        match event {
            // The run read one message it was steered with: it is in the
            // transcript now.
            RunEvent::Steered { run, text } => {
                self.flows.steered(run, text);
            }
            RunEvent::RunStart { run, .. } => {
                self.flows.run_started(run);
            }
            // Top-level or nested, at any depth: a script's `vcs_land`
            // proposes as the model's does. A set, so a nested call and
            // the call that made it propose once.
            RunEvent::ToolEnd { run, call_id, .. }
                if self
                    .runs
                    .iter()
                    .find(|r| &r.id == run)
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
                    && self.role == ReplicaRole::Computer =>
            {
                out.preview_landing = Some(run.clone());
            }
            _ => {}
        }
        out
    }
}

impl Workspace {
    pub(crate) fn replica(&mut self) -> Replica<'_> {
        let now = self.now();
        let role = if self.draws_remote_views() {
            ReplicaRole::Phone
        } else {
            ReplicaRole::Computer
        };
        Replica {
            runs: &mut self.runs,
            catalog: &mut self.catalog,
            flows: &mut self.flows,
            closed: &mut self.closed,
            kept_branch: &mut self.kept_branch,
            proposed: &mut self.proposed,
            pull_requests: &mut self.pull_requests,
            branch_code: &mut self.branch_code,
            query_result: &mut self.query_result,
            ui_state: &mut self.ui_state,
            crdt: &mut self.crdt,
            hlc: &mut self.hlc,
            now,
            role,
        }
    }

    /// Shows what another interface shows alike: `synced`, from the host,
    /// in place of what this one had. Class A CRDT state is joined rather
    /// than blindly overwritten so newer local offline edits survive
    /// snapshots. The screen stays if its run is still there.
    pub(crate) fn restore(&mut self, synced: Synced, cx: &mut Context<Self>) {
        let typed = self.query.read(cx).text().to_owned();
        if typed.trim().is_empty() || typed == self.catalog.store.sample_query {
            let sample = synced.catalog.store.sample_query.clone();
            self.query
                .update(cx, |input, cx| input.set_text(sample, cx));
        }
        let signed_in =
            !self.catalog.pull_requests && synced.catalog.pull_requests;
        self.replica().restore(synced);
        self.sync_next_model();
        self.restore_projects();
        self.rebuild_plugin_keys();
        if signed_in {
            self.forge_signed_in(cx);
        }
        self.sync_placeholder(cx);
        self.sync_composer_draft(cx);
        self.settle_replaced_runs(cx);
        if let crate::route::Route::PullRequest(run) = &self.route
            && !self.pull_requests.contains_key(run)
        {
            // A draft preparation failed while this device was away (before
            // Snapshot/Merkle resync): leave the loading screen instead of
            // sticking on a spinner forever.
            self.back(cx);
        }
    }

    /// What this interface shows that every other must show too.
    pub fn synced(&self) -> Synced {
        // Every field is named, so a new one is put on one side or the
        // other before this compiles.
        let Self {
            runs,
            catalog,
            flows,
            closed,
            kept_branch,
            proposed,
            pull_requests,
            branch_code,
            query_result,
            ui_state,
            crdt,
            // The device's own.
            hlc: _,
            clock: _,
            blob_cache: _,
            name: _,
            route: _,
            back_stack: _,
            current: _,
            composer: _,
            composer_draft_shown: _,
            composer_draft_key_loaded: _,
            history_filter: _,
            query: _,
            attachments: _,
            searching: _,
            search: _,
            events_open: _,
            sheet_open: _,
            // Device-local per-run UI presentation state.
            run_ui: _,
            hovered_run: _,
            forking: _,
            // Shown on each, dismissed on each.
            dialog: _,
            // A landing's card, as this device asked, waits and puts it
            // away; what the host did to the chat is in its run.
            landings: _,
            plan_alert: _,
            next_model: _,
            next_model_picked: _,
            fork_model: _,
            picker: _,
            model_search: _,
            inspector_shown: _,
            // How this window is laid out and filtered.
            details_open: _,
            panel_details: _,
            pictures: _,
            pane_title: _,
            zoom: _,
            interface_settings: _,
            history_project: _,
            runs_shape_version: _,
            open_notes: _,
            // Onboarding and pairing are each device's own.
            setup: _,
            pairing: _,
            pair_address: _,
            pair_code: _,
            phone_name: _,
            repo_filter: _,
            repos_expanded: _,
            first_task: _,
            pr_title: _,
            reviewers: _,
            project: _,
            new_run_issue: _,
            issue_word_open: _,
            open_projects: _,
            switcher_open: _,
            repo_row_menu: _,
            adding_to: _,
            awaiting_new_project: _,
            project_name: _,
            all_runs: _,
            project_menu: _,
            composer_unseen: _,
            inbox_at: _,
            inbox_frame: _,
            answers: _,
            setup_goal: _,
            setup_finished: _,
            setup_motion: _,
            reduce_motion: _,
            slash_selected: _,
            slash_dismissed: _,
            slash_seen: _,
            transcript: _,
            listed: _,
            follow: _,
            focus: _,
            replays: _,
            next_replay: _,
            ticking: _,
            phone_preview: _,
            column_tabs: _,
            revealed_column: _,
            mirrored: _,
            frame: _,
            system_bars: _,
            width: _,
            height: _,
            origin: _,
            _subscriptions: _,
            weak: _,
            // Plugins keep what interfaces share in their records, which
            // are folded into the runs.
            plugin_requests: _,
            // Each window's own: a phone's views, a computer's asks.
            remote_views: _,
            calls: _,
            asker: _,
            phone_views: _,
            plugin_focus: _,
            // Editors of drafts kept in `ui_state`, each window's own.
            tree_inputs: _,
            tree_widgets: _,
            // A note over the composer is the window's own.
            composer_note: _,
            // Where each window is on the Plugins screen is its own.
            plugins_screen: _,
            inspector_plugin: _,
            inspector_everywhere: _,
            composer_replaced: _,
            composer_back: _,
            plugin_keys: _,
            github_issue_ref: _,
        } = self;
        let (queued, resuming) = flows.to_synced_maps();
        Synced {
            runs: runs.clone(),
            catalog: catalog.clone(),
            queued,
            resuming,
            closed: closed.clone(),
            kept_branch: kept_branch.clone(),
            proposed: proposed.clone(),
            pull_requests: pull_requests.clone(),
            branch_code: branch_code.clone(),
            query_result: query_result.clone(),
            ui_state: ui_state.clone(),
            crdt: crdt.clone(),
        }
    }

    /// Builds this workspace's phone-visible Class B BLAKE3 [`ClassBMerkle`]
    /// spanning `catalog`, `runs`, and `views` (ADR 0072 Phase 4).
    pub fn class_b_merkle(&self) -> crate::class_b::ClassBMerkle {
        crate::class_b::ClassBMerkle::from_synced_owned(
            self.synced(),
            &self.cached_views(),
        )
    }

    /// Builds the computer's Class B BLAKE3 [`ClassBMerkle`] scoped to the
    /// ADR 0046 views currently built for `device`.
    pub fn class_b_merkle_for(
        &self,
        device: &str,
    ) -> crate::class_b::ClassBMerkle {
        crate::class_b::ClassBMerkle::from_synced_owned(
            self.synced(),
            &self.phone_views_for(device),
        )
    }

    /// Unified 5-domain BLAKE3 [`heiko_crdt::merkle::RootDigest`] over this
    /// workspace's Class A CRDT state, executed Class C intents, and Class B
    /// Merkle trees.
    pub fn root_digest(
        &self,
        executed_intents: &heiko_crdt::dot::DotContext,
    ) -> heiko_crdt::merkle::RootDigest {
        self.class_b_merkle()
            .root_digest(&self.crdt, executed_intents)
    }

    /// 32-byte BLAKE3 root commitment of this workspace (empty `DotContext`).
    pub fn root_hash(&self) -> heiko_crdt::canonical::Hash {
        self.root_digest(&heiko_crdt::dot::DotContext::new())
            .root_hash()
    }

    /// Unified 5-domain BLAKE3 [`heiko_crdt::merkle::RootDigest`] on the
    /// computer scoped to `device`'s requested views.
    pub fn root_digest_for(
        &self,
        device: &str,
        executed_intents: &heiko_crdt::dot::DotContext,
    ) -> heiko_crdt::merkle::RootDigest {
        self.class_b_merkle_for(device)
            .root_digest(&self.crdt, executed_intents)
    }

    /// 32-byte BLAKE3 root commitment on the computer scoped to `device`'s
    /// requested views (empty `DotContext`).
    pub fn root_hash_for(&self, device: &str) -> heiko_crdt::canonical::Hash {
        self.root_digest_for(device, &heiko_crdt::dot::DotContext::new())
            .root_hash()
    }

    /// Computes per-device [`heiko_crdt::merkle::RootDigest`]s for `devices`,
    /// hashing shared `catalog`, `runs`, and `crdt_state` domains once and
    /// scoping `views` to each individual device.
    pub fn root_digests_for_phones(
        &self,
        devices: &[String],
    ) -> Vec<(String, heiko_crdt::merkle::RootDigest)> {
        let views_by_device = devices
            .iter()
            .map(|device| (device.clone(), self.phone_views_for(device)))
            .collect();
        crate::class_b::ClassBMerkle::root_digests_for_devices(
            self.synced(),
            &self.crdt,
            &heiko_crdt::dot::DotContext::new(),
            views_by_device,
        )
    }

    /// Snapshot of this workspace's complete offline phone replica for atomic
    /// persistence in `replica.cbor` (ADR 0072 §5).
    pub fn persisted_replica(&self) -> crate::class_b::PersistedReplica {
        let mut synced = self.synced();
        synced.strip_for_phones();
        crate::class_b::PersistedReplica {
            version: 1,
            hlc: self.hlc,
            synced,
            views: self.cached_views(),
        }
    }

    /// Restores a persisted offline phone replica (`replica.cbor`) on cold
    /// start, populating cached runs, catalog, Class A CRDT + HLC, and ADR
    /// 0046 `ViewCache` entries immediately before any network traffic.
    pub fn restore_replica(
        &mut self,
        replica: crate::class_b::PersistedReplica,
        cx: &mut Context<Self>,
    ) {
        self.hlc = replica.hlc;
        self.restore(replica.synced, cx);
        if !replica.views.is_empty() {
            self.seed_remote_views(replica.views, cx);
        }
    }

    /// Applies reconciled Class B BLAKE3 Merkle state directly into this
    /// workspace while preserving any newer local Class A CRDT edits.
    pub fn apply_merkle_state(
        &mut self,
        merkle: &crate::class_b::ClassBMerkle,
        cx: &mut Context<Self>,
    ) -> Result<(), heiko_crdt::canonical::CanonicalError> {
        let synced = merkle.to_synced(self.crdt.clone())?;
        self.restore(synced, cx);
        let views = merkle.views_map()?;
        self.replace_remote_views(views, cx);
        Ok(())
    }

    /// Applies reconciled Class B BLAKE3 Merkle state for a single `domain`
    /// without clobbering unrelated domains.
    pub fn apply_merkle_domain(
        &mut self,
        domain: heiko_crdt::sync::Domain,
        merkle: &crate::class_b::ClassBMerkle,
        cx: &mut Context<Self>,
    ) -> Result<(), heiko_crdt::canonical::CanonicalError> {
        match domain {
            heiko_crdt::sync::Domain::Views => {
                let views = merkle.views_map()?;
                self.replace_remote_views(views, cx);
            }
            heiko_crdt::sync::Domain::Catalog
            | heiko_crdt::sync::Domain::Runs => {
                let synced = merkle.to_synced(self.crdt.clone())?;
                self.restore(synced, cx);
            }
        }
        Ok(())
    }
}

/// A phone's side of the heartbeat's anti-entropy (ADR 0072 §6): what it
/// asks the computer when roots differ, and what it makes of the
/// answers. `remote` sends what these return; tests drive them the same
/// way.
impl Workspace {
    /// What to ask the computer whose roots are `host`: this phone's
    /// whole Class A state when that part differs (the computer joins it
    /// and answers with its own), and a probe of each Class B domain
    /// that differs.
    pub fn heartbeat_asks(
        &self,
        host: &heiko_crdt::merkle::RootDigest,
    ) -> Vec<crate::phones::PhoneUp> {
        use heiko_crdt::{dot::DotContext, merkle::NibblePrefix, sync::Domain};

        use crate::phones::PhoneUp;
        let local = self
            .class_b_merkle()
            .root_digest(self.crdt(), &DotContext::new());
        let mut asks = Vec::new();
        if local.crdt_state != host.crdt_state {
            asks.push(PhoneUp::SyncClassA(Box::new(self.crdt().clone())));
        }
        for (domain, ours, theirs) in [
            (Domain::Catalog, local.catalog, host.catalog),
            (Domain::Runs, local.runs, host.runs),
            (Domain::Views, local.views, host.views),
        ] {
            if ours != theirs {
                asks.push(PhoneUp::MerkleProbe {
                    domain,
                    prefixes: vec![NibblePrefix::root()],
                });
            }
        }
        asks
    }

    /// Takes the computer's answer to a probe of `domain`: drops what it
    /// says is gone, and returns what to ask next (deeper probes, leaves
    /// to fetch) and whether anything changed.
    pub fn take_merkle_reply(
        &mut self,
        domain: heiko_crdt::sync::Domain,
        answers: &[(
            heiko_crdt::merkle::NibblePrefix,
            heiko_crdt::merkle::NodeSummary,
        )],
        cx: &mut Context<Self>,
    ) -> (Vec<crate::phones::PhoneUp>, bool) {
        use crate::phones::PhoneUp;
        let mut merkle = self.class_b_merkle();
        let step = heiko_crdt::sync::reconcile_merkle_reply(
            merkle.map_mut(domain),
            answers,
        );
        let changed = !step.deleted_keys.is_empty();
        if changed {
            let _ = self.apply_merkle_domain(domain, &merkle, cx);
        }
        let mut asks = Vec::new();
        if !step.next_probes.is_empty() {
            asks.push(PhoneUp::MerkleProbe {
                domain,
                prefixes: step.next_probes,
            });
        }
        if !step.fetch_keys.is_empty() {
            asks.push(PhoneUp::MerkleFetch {
                domain,
                keys: step.fetch_keys,
            });
        }
        (asks, changed)
    }

    /// Takes the leaves the computer sent for `domain`.
    pub fn take_merkle_put(
        &mut self,
        domain: heiko_crdt::sync::Domain,
        entries: Vec<(Vec<u8>, Vec<u8>)>,
        deleted: &[Vec<u8>],
        cx: &mut Context<Self>,
    ) {
        let mut merkle = self.class_b_merkle();
        merkle.apply_put(domain, entries, deleted);
        let _ = self.apply_merkle_domain(domain, &merkle, cx);
    }
}
