//! What every interface of one heiko must show alike: the computer's
//! window and each phone (decision 0013). The rest of a workspace is
//! the device's own: where it is, what is typed, what is open.

use std::collections::{BTreeMap, HashMap, HashSet};

use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_crdt::{dot::HlcClock, store::JoinSemilattice as _};
use heiko_ui_plugin::{ProjectId, vcs::Landing};
use serde::{Deserialize, Serialize};

use super::{
    ClassAStamp,
    MAX_BRANCH_CODE,
    RunFlows,
    WorkspaceEvent,
    inherited_items,
    is_streaming_delta,
};
use crate::{
    catalog::{Catalog, Project, Repo},
    class_a::ClassAState,
    models::ModelChoice,
    project_workspace::ProjectWorkspaceSnapshot,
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
    #[n(5)]
    pub kept_branch: Option<RunId>,
    #[n(6)]
    pub proposed: HashSet<RunId>,
    #[n(7)]
    pub pull_requests: HashMap<RunId, PullRequest>,
    #[n(8)]
    pub branch_code: HashMap<(RunId, RunId), CodeState>,
    #[n(9)]
    pub query_result: Option<Result<heiko_store::Table, String>>,
    #[n(10)]
    pub ui_state: heiko_ui_plugin::UiState,
    /// Class A causal delta-CRDT state (ADR 0072 Phase 3).
    #[n(11)]
    #[serde(default)]
    pub crdt: ClassAState,
    /// Per-project always-on workspace snapshots (ADR 0078).
    #[n(12)]
    #[serde(default)]
    pub project_workspaces: BTreeMap<ProjectId, ProjectWorkspaceSnapshot>,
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
            kept_branch: &mut self.kept_branch,
            proposed: &mut self.proposed,
            pull_requests: &mut self.pull_requests,
            branch_code: &mut self.branch_code,
            project_workspaces: &mut self.project_workspaces,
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
            kept_branch: &mut self.kept_branch,
            proposed: &mut self.proposed,
            pull_requests: &mut self.pull_requests,
            branch_code: &mut self.branch_code,
            project_workspaces: &mut self.project_workspaces,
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
    pub kept_branch: &'a mut Option<RunId>,
    pub proposed: &'a mut HashSet<RunId>,
    pub pull_requests: &'a mut HashMap<RunId, PullRequest>,
    pub branch_code: &'a mut HashMap<(RunId, RunId), CodeState>,
    pub project_workspaces:
        &'a mut BTreeMap<ProjectId, ProjectWorkspaceSnapshot>,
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
        if !self.catalog.projects.is_empty() {
            self.project_workspaces
                .retain(|id, _| self.catalog.is_listed_project(id));
        }
    }

    pub fn stamp_close_run(&mut self, run: RunId) -> WorkspaceEvent {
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

    pub fn push_run(&mut self, mut run: RunView) {
        run.fork_request = None;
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
        self.project_workspaces
            .retain(|id, _| self.catalog.is_listed_project(id));
    }

    pub fn set_project_workspace(
        &mut self,
        snapshot: ProjectWorkspaceSnapshot,
    ) -> bool {
        if self
            .project_workspaces
            .get(&snapshot.project)
            .is_some_and(|existing| existing.revision > snapshot.revision)
        {
            return false;
        }
        if !self.catalog.projects.is_empty()
            && !self.catalog.is_listed_project(&snapshot.project)
        {
            return false;
        }
        self.project_workspaces
            .insert(snapshot.project.clone(), snapshot.sanitized());
        true
    }

    pub fn replace_runs(&mut self, runs: Vec<RunView>) {
        *self.runs = runs;
        let live: HashSet<&RunId> =
            self.runs.iter().map(|run| &run.id).collect();
        self.pull_requests.retain(|id, _| live.contains(id));
        self.proposed.retain(|id| live.contains(id));
        self.branch_code
            .retain(|(a, b), _| live.contains(a) && live.contains(b));
    }

    pub fn restore(&mut self, synced: Synced) {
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
            project_workspaces,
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
        *self.project_workspaces = project_workspaces;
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

    pub fn set_branch_code(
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

    pub fn landed_err(&mut self, run: &RunId, error: String) -> bool {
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

    pub fn landed_ok(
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

    pub fn landing_finished(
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

    pub fn landed_itself(&mut self, record: LandingRecord) {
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

    pub fn dropped_ok(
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

    pub fn set_landing_queue(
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
            HostUpdate::BranchKept(run) => {
                *self.kept_branch = Some(run.clone());
            }
            HostUpdate::ProjectWorkspace(snapshot) => {
                self.set_project_workspace((**snapshot).clone());
            }
            HostUpdate::ProjectWorkspaceRejected { .. }
            | HostUpdate::ProjectWorkspaceFileDiff { .. }
            | HostUpdate::Alert { .. }
            | HostUpdate::ShipFailed { .. }
            | HostUpdate::LaunchFailed { .. }
            | HostUpdate::ProjectCreationFinished { .. }
            | HostUpdate::RepositoryFinished { .. }
            | HostUpdate::SayFinished { .. }
            | HostUpdate::Stopped(_)
            | HostUpdate::LandingPreview { .. }
            | HostUpdate::Dropped { result: Err(_), .. }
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
        let mut out = AppliedEvent::default();
        let fold_plugins = self.role == ReplicaRole::Computer;
        if is_streaming_delta(event) {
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
            RunEvent::Steered { run, text, .. } => {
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
