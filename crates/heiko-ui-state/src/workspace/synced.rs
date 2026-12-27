//! What every interface of one heiko must show alike: the computer's
//! window and each phone (decision 0013). The rest of a workspace is
//! the device's own: where it is, what is typed, what is open.

use std::collections::{HashMap, HashSet};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::{dot::HlcClock, store::JoinSemilattice as _};
use serde::{Deserialize, Serialize};

use super::{RunFlows, inherited_items, is_streaming_delta};
use crate::{
    catalog::{Catalog, Project, Repo},
    class_a::ClassAState,
    models::ModelChoice,
    pull_request::{PrState, PullRequest},
    update::HostUpdate,
    view::{
        ChildKind,
        ChildRun,
        Ending,
        Item,
        Origin,
        Picture,
        RunStatus,
        RunView,
    },
};

/// Role of a replica applying [`HostUpdate`]s and [`RunEvent`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaRole {
    /// Host computer (`Workspace` on desktop or `HeadlessState` in `heiko serve`):
    /// folds plugin reports/records via the local UI plugin registry and mints
    /// host-side Class A CRDT transitions (`show_project`).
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
    /// Derived [`HostUpdate`]s (`PluginFolded`, `ClassADelta`) to
    /// broadcast to mirrored phones after the original update.
    pub mirror_updates: Vec<HostUpdate>,
    /// Whether the structural run list or closed set changed.
    pub runs_shape_changed: bool,
}

/// Follow-up messages and structural change metadata produced by
/// [`Synced::apply_event`].
#[derive(Debug, Default)]
pub struct AppliedEvent {
    /// Derived [`HostUpdate`]s (`PluginFolded`) to broadcast to
    /// mirrored phones after the streamed event.
    pub mirror_updates: Vec<HostUpdate>,
    /// Whether `event` was a pure streaming delta (`TextDelta`, `ThinkingDelta`,
    /// `ToolCallDelta`).
    pub is_streaming_delta: bool,
    /// Whether the structural run list or closed set changed.
    pub runs_shape_changed: bool,
}

/// The part of a [`Workspace`] the host's updates decide. Two
/// interfaces of one heiko that have had the same updates are equal here.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Synced {
    #[n(0)]
    pub runs: Vec<RunView>,
    #[n(1)]
    pub catalog: Catalog,
    #[n(2)]
    pub queued: HashMap<RunId, Vec<String>>,
    #[n(3)]
    pub resuming: HashMap<RunId, RunStatus>,
    #[n(4)]
    pub closed: HashSet<RunId>,
    #[n(7)]
    pub pull_requests: HashMap<RunId, PullRequest>,
    #[n(9)]
    pub query_result: Option<Result<heiko_store::Table, String>>,
    #[n(10)]
    pub ui_state: heiko_ui_plugin::UiState,
    /// Class A causal delta-CRDT state (ADR 0072 Phase 3).
    #[n(11)]
    #[serde(default)]
    pub crdt: ClassAState,
}

impl Synced {
    /// Authoritative toolkit-free [`HostUpdate`] reducer over [`Synced`],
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
            HostUpdate::Event(event) if is_streaming_delta(event)
        );
        let out = Replica {
            runs: &mut self.runs,
            catalog: &mut self.catalog,
            flows,
            closed: &mut self.closed,
            pull_requests: &mut self.pull_requests,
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

    /// Authoritative toolkit-free [`RunEvent`] reducer over [`Synced`],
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
            pull_requests: &mut self.pull_requests,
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

/// Borrowed, toolkit-free view over the replicated core shared by [`super::headless::HeadlessWorkspace`]
/// and [`Synced`].
pub struct Replica<'a> {
    pub runs: &'a mut Vec<RunView>,
    pub catalog: &'a mut Catalog,
    pub flows: &'a mut RunFlows,
    pub closed: &'a mut HashSet<RunId>,
    pub pull_requests: &'a mut HashMap<RunId, PullRequest>,
    pub query_result: &'a mut Option<Result<heiko_store::Table, String>>,
    pub ui_state: &'a mut heiko_ui_plugin::UiState,
    pub crdt: &'a mut ClassAState,
    pub hlc: &'a mut HlcClock,
    pub now: u64,
    pub role: ReplicaRole,
}

impl Replica<'_> {
    pub fn project_class_a(&mut self) {
        self.crdt.project_ui(self.ui_state);
        self.crdt.project_closed(self.closed);
        self.crdt.project_hidden(self.catalog);
        self.crdt
            .project_model_settings(&mut self.catalog.models.settings);
    }

    pub fn push_run(&mut self, mut run: RunView) {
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

    pub fn add_history(&mut self, runs: Vec<RunView>) {
        for run in runs {
            if !self.runs.iter().any(|r| r.id == run.id) {
                self.runs.push(run);
            }
        }
    }

    pub fn set_catalog(&mut self, catalog: Catalog) {
        self.closed.extend(catalog.closed_runs.iter().cloned());
        crate::plugins::know(&catalog.plugins);
        *self.catalog = catalog;
        self.catalog.settle_projects();
        self.project_class_a();
    }

    pub fn replace_runs(&mut self, runs: Vec<RunView>) {
        *self.runs = runs;
        let live: HashSet<&RunId> =
            self.runs.iter().map(|run| &run.id).collect();
        self.pull_requests.retain(|id, _| live.contains(id));
    }

    pub fn restore(&mut self, synced: Synced) {
        let Synced {
            runs,
            catalog,
            queued,
            resuming,
            closed,
            pull_requests,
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
        *self.pull_requests = pull_requests;
        *self.query_result = query_result;
        *self.ui_state = ui_state;
        self.project_class_a();
        self.replace_runs(runs);
    }

    pub fn add_repo(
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

    pub fn heiko_starts(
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

    pub fn call_ended(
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

    pub fn resumed(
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

    pub fn resume_failed(&mut self, run: &RunId) -> bool {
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

    pub fn steer(&mut self, run: RunId, text: String) -> bool {
        let reopened =
            self.crdt.is_closed(&run) != Some(true) && self.closed.remove(&run);
        self.flows.steer(run, text);
        reopened
    }

    pub fn retitle(&mut self, run: &RunId, title: &str) {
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

    pub fn set_pull_request(&mut self, run: &RunId, pr: PullRequest) {
        self.pull_requests.insert(run.clone(), pr);
    }

    pub fn set_pull_request_state(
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

    pub fn set_pull_request_merged(&mut self, run: &RunId, prs: usize) {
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

    pub fn set_query_result(
        &mut self,
        result: Result<heiko_store::Table, String>,
    ) {
        *self.query_result = Some(result);
    }

    pub fn apply_update(&mut self, update: &HostUpdate) -> AppliedUpdate {
        let mut out = AppliedUpdate::default();
        match update {
            HostUpdate::Event(event) => {
                let ev_out = self.apply_event(event);
                out.mirror_updates = ev_out.mirror_updates;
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
            HostUpdate::Run(run) | HostUpdate::Launched { view: run, .. } => {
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
            HostUpdate::RunHeads { run, heads } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| &view.id == run)
                {
                    view.heads = heads.clone();
                }
            }
            HostUpdate::PullRequestMerged { run, prs } => {
                self.set_pull_request_merged(run, *prs);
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
            HostUpdate::Steered { run, text, .. } => {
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
            HostUpdate::Alert { .. }
            | HostUpdate::ShipFailed { .. }
            | HostUpdate::LaunchFailed { .. }
            | HostUpdate::ProjectCreationFinished { .. }
            | HostUpdate::RepositoryFinished { .. }
            | HostUpdate::SayFinished { .. }
            | HostUpdate::Stopped(_)
            | HostUpdate::Picture { .. }
            | HostUpdate::Views { .. }
            | HostUpdate::Called { .. }
            | HostUpdate::PluginFetched { .. }
            | HostUpdate::PluginActionFinished { .. }
            | HostUpdate::PluginReply { .. }
            | HostUpdate::Setup(_)
            | HostUpdate::MerkleReply { .. }
            | HostUpdate::MerklePut { .. }
            | HostUpdate::RootHeartbeat { .. } => {}
        }
        out
    }

    pub fn apply_event(&mut self, event: &RunEvent) -> AppliedEvent {
        let mut out = AppliedEvent {
            is_streaming_delta: is_streaming_delta(event),
            runs_shape_changed: matches!(
                event,
                RunEvent::RunStart { .. }
                    | RunEvent::RunEnd { .. }
                    | RunEvent::TurnStart { .. }
            ),
            ..Default::default()
        };
        if let Some(view) = self.runs.iter_mut().find(|v| &v.id == event.run())
            && let Some((plugin, state, effects)) = view
                .apply_with_plugins(event, self.role == ReplicaRole::Computer)
        {
            out.mirror_updates.push(HostUpdate::PluginFolded {
                run: view.id.clone(),
                plugin,
                state,
                effects,
            });
        }
        match event {
            RunEvent::RunEnd { run, .. } => self.flows.run_ended(run),
            RunEvent::Steered { run, text, .. } => {
                self.flows.steered(run, text);
            }
            RunEvent::RunStart { run, .. } => {
                self.flows.run_started(run);
            }
            _ => {}
        }
        out
    }
}
