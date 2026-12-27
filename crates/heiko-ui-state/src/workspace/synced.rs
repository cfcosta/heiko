//! What every interface of one heiko must show alike: the computer's
//! window and each phone (decision 0013). The rest of a workspace is
//! the device's own: where it is, what is typed, what is open.

use std::collections::{HashMap, HashSet};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::{dot::HlcClock, store::JoinSemilattice as _};
use serde::{Deserialize, Serialize};

use super::inherited_items;
use crate::{
    catalog::{Catalog, Project, Repo},
    class_a::ClassAState,
    pull_request::{PrState, PullRequest},
    update::HostUpdate,
    view::{ChildKind, ChildRun, Ending, Item, Origin, RunStatus, RunView},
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
    pub fn apply_update(
        &mut self,
        hlc: &mut HlcClock,
        now: u64,
        update: &HostUpdate,
    ) -> AppliedUpdate {
        self.apply_as(ReplicaRole::Computer, hlc, now, update)
    }

    fn project_class_a(&mut self) {
        self.crdt.project_ui(&mut self.ui_state);
        self.crdt.project_closed(&mut self.closed);
        self.crdt.project_hidden(&mut self.catalog);
        self.crdt
            .project_model_settings(&mut self.catalog.models.settings);
    }

    fn push_run(&mut self, mut run: RunView) {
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

    fn add_history(&mut self, runs: Vec<RunView>) {
        for run in runs {
            if !self.runs.iter().any(|r| r.id == run.id) {
                self.runs.push(run);
            }
        }
    }

    fn set_catalog(&mut self, catalog: Catalog) {
        self.closed.extend(catalog.closed_runs.iter().cloned());
        crate::plugins::know(&catalog.plugins);
        self.catalog = catalog;
        self.catalog.settle_projects();
        self.project_class_a();
    }

    fn replace_runs(&mut self, runs: Vec<RunView>) {
        self.runs = runs;
        let live: HashSet<&RunId> =
            self.runs.iter().map(|run| &run.id).collect();
        self.pull_requests.retain(|id, _| live.contains(id));
    }

    fn restore(&mut self, hlc: &mut HlcClock, now: u64, synced: Synced) {
        let Synced {
            runs,
            catalog,
            closed,
            pull_requests,
            query_result,
            ui_state,
            crdt,
        } = synced;
        if let Some(max) = crdt.max_hlc() {
            hlc.receive(max, now);
        }
        self.crdt.join(crdt);
        crate::plugins::know(&catalog.plugins);
        self.catalog = catalog;
        self.catalog.settle_projects();
        self.closed = closed;
        self.pull_requests = pull_requests;
        self.query_result = query_result;
        self.ui_state = ui_state;
        self.project_class_a();
        self.replace_runs(runs);
    }

    fn add_repo(
        &mut self,
        role: ReplicaRole,
        project: Project,
        repo: Repo,
    ) -> Option<ClassAState> {
        let id = project.id.clone();
        let delta = if !project.hidden && role == ReplicaRole::Computer {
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

    fn resumed(&mut self, resume: &crate::update::Resumption) -> bool {
        use crate::update::Input;
        let run = &resume.run;
        let Some(at) = self.runs.iter().position(|view| &view.id == run) else {
            return false;
        };
        let mut view = self.runs.remove(at);
        view.switch_model(&resume.model.model, resume.model.effort.label());
        if self.crdt.is_closed(run) != Some(true) {
            self.closed.remove(run);
        }
        match &resume.input {
            Input::Person { prompt, pictures } => {
                view.push_user(prompt.clone());
                view.push_pictures(pictures.clone());
            }
            Input::Heiko(prompt) => {
                view.items.push(Item::Heiko(prompt.clone()))
            }
            Input::Background(ended) => {
                view.call_ended(ended, None);
            }
        }
        view.status = RunStatus::Planning;
        self.runs.insert(0, view);
        true
    }

    fn retitle(&mut self, run: &RunId, title: &str) {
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

    fn set_pull_request(&mut self, run: &RunId, pr: PullRequest) {
        self.pull_requests.insert(run.clone(), pr);
    }

    fn set_pull_request_state(&mut self, run: &RunId, state: PrState) -> bool {
        if let Some(pr) = self.pull_requests.get_mut(run) {
            pr.state = state;
            true
        } else {
            false
        }
    }

    fn set_pull_request_merged(&mut self, run: &RunId, prs: usize) {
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

    fn set_query_result(&mut self, result: Result<heiko_store::Table, String>) {
        self.query_result = Some(result);
    }

    pub(super) fn apply_as(
        &mut self,
        role: ReplicaRole,
        hlc: &mut HlcClock,
        now: u64,
        update: &HostUpdate,
    ) -> AppliedUpdate {
        let mut out = AppliedUpdate::default();
        match update {
            HostUpdate::Event(event) => return self.apply_event(event, role),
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
            HostUpdate::Resumed(resume) => {
                out.runs_shape_changed = self.resumed(resume)
            }
            HostUpdate::CallEnded { run, ended, text } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| &view.id == run)
                {
                    view.call_ended(ended, text.clone());
                }
            }
            HostUpdate::Steered { run, .. } => {
                out.runs_shape_changed = self.crdt.is_closed(run) != Some(true)
                    && self.closed.remove(run);
            }
            HostUpdate::Pictures { run, pictures } => {
                if let Some(view) =
                    self.runs.iter_mut().find(|view| &view.id == run)
                {
                    view.push_pictures(pictures.clone());
                }
            }
            HostUpdate::PluginRecord { run, plugin, body }
            | HostUpdate::PluginFold { run, plugin, body } => {
                if role == ReplicaRole::Computer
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
                if role == ReplicaRole::Phone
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
                    self.add_repo(role, project.clone(), (**repo).clone())
                {
                    out.mirror_updates
                        .push(HostUpdate::ClassADelta(Box::new(delta)));
                }
            }
            HostUpdate::Snapshot(synced) => {
                self.restore(hlc, now, (**synced).clone());
                out.runs_shape_changed = true;
            }
            HostUpdate::Ui(event) => {
                self.ui_state.apply(event);
            }
            HostUpdate::UiState(state) => {
                self.ui_state = state.clone();
                self.project_class_a();
            }
            HostUpdate::ClassADelta(delta) => {
                if let Some(max) = delta.max_hlc() {
                    hlc.receive(max, now);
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

    pub fn apply_event(
        &mut self,
        event: &RunEvent,
        role: ReplicaRole,
    ) -> AppliedUpdate {
        let mut out = AppliedUpdate {
            runs_shape_changed: matches!(
                event,
                RunEvent::RunStart { .. }
                    | RunEvent::RunEnd { .. }
                    | RunEvent::TurnStart { .. }
            ),
            ..Default::default()
        };
        if let Some(view) = self.runs.iter_mut().find(|v| &v.id == event.run())
            && let Some((plugin, state, effects)) =
                view.apply_with_plugins(event, role == ReplicaRole::Computer)
        {
            out.mirror_updates.push(HostUpdate::PluginFolded {
                run: view.id.clone(),
                plugin,
                state,
                effects,
            });
        }
        out
    }
}
