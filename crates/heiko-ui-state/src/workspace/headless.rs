//! The workspace's state and transitions without a toolkit: what a view
//! written as a plain function of state (`fn view(s: &State, cx) -> El`)
//! reads, and the verbs it calls.
//!
//! [`HeadlessWorkspace`] mirrors what a frontend workspace keeps
//! and does for navigation, onboarding, the workspace switcher and the
//! collaborative composer draft. It never emits: every verb returns the
//! [`WorkspaceEvent`]s the host should carry out. Text fields are
//! [`TextFieldState`]s, which hold their text as data.

use std::collections::{BTreeMap, HashMap};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::{
    Hash,
    JoinSemilattice,
    dot::{DotContext, HlcClock, ReplicaId},
    egwalker::DraftSlot,
    merkle::{NibblePrefix, NodeSummary, RootDigest},
    sync::{Domain, MerkleChunk, VerifiedReconciler},
};
use heiko_ui_plugin::{OwnerId, RepoId, UiEvent, points::SetupAt};

use super::{
    AppliedUpdate,
    ClassAEdit,
    HostCommand,
    Synced,
    WorkspaceEvent,
    replies,
};
use crate::{
    class_a::{COMPOSER_DRAFT_PLUGIN, ClassAState},
    class_b::{ClassBMerkle, PersistedReplica},
    launch::{Launch, LaunchAsk, Launches, Source},
    pairing::{PairRequest, PairStep, Pairing, PairingUpdate},
    phones::PhoneUp,
    route::{Route, Tab},
    setup::{Setup, SetupPage, SetupStep, SetupUpdate},
    tabs::{DESKTOP, PHONE, TABS, TabSize, Tabs, Thing},
    update::HostUpdate,
    view::RunView,
};

/// A composer may have a saved draft before it has a submission target.
#[derive(Clone, Copy)]
pub enum ComposerTarget<'a> {
    NewRun,
    Reply(&'a RunView),
}

impl<'a> ComposerTarget<'a> {
    pub fn run(self) -> Option<&'a RunView> {
        match self {
            Self::NewRun => None,
            Self::Reply(run) => Some(run),
        }
    }
}

/// How many screens the way back remembers; older ones are forgotten.
pub const BACK_STACK_DEPTH: usize = 64;

/// A text field as data: its UTF-8 text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TextFieldState {
    text: String,
}

impl TextFieldState {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }

    pub fn clear(&mut self) {
        self.text.clear();
    }
}

/// Every text field the workspace holds as data.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WorkspaceFields {
    pub composer: TextFieldState,
    /// A computer's typed address.
    pub pair_address: TextFieldState,
    pub repo_filter: TextFieldState,
}

/// The switcher can explain why an unavailable provider cannot be chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginSetupStep {
    pub page: SetupPage,
    pub disabled: bool,
}

enum SetupOutcome {
    Connected,
    Skipped,
}

fn next_setup_page(
    steps: &[PluginSetupStep],
    at: SetupAt,
    after: Option<SetupPage>,
) -> Option<SetupPage> {
    let start = match after {
        Some(page) => steps.iter().position(|s| s.page == page)? + 1,
        None => 0,
    };
    steps[start..]
        .iter()
        .find(|s| !s.disabled && s.page.at == at)
        .map(|s| s.page)
}

/// What applying a host update gives back: updates to pass on to
/// mirrored phones, and events for the host to carry out.
#[derive(Debug, Default)]
pub struct Applied {
    pub mirror_updates: Vec<HostUpdate>,
    pub events: Vec<WorkspaceEvent>,
}

/// Staged, generation-pinned Class B Merkle reconciliation session (issues
/// #78 and #79).
///
/// Keeps all in-flight deletions, verified summaries, and fetched leaf bytes
/// isolated from [`HeadlessWorkspace::synced`] until both maps converge to
/// the advertised `target` roots and decode cleanly.
struct ClassBReconcileSession {
    generation: u64,
    target: RootDigest,
    catalog: VerifiedReconciler,
    runs: VerifiedReconciler,
    /// True if live streamed Class B `HostUpdate`s mutated local state while
    /// this pinned round was in flight (prevents rolling back newer updates).
    live_stream_mutated: bool,
}

impl ClassBReconcileSession {
    fn new(local: ClassBMerkle, generation: u64, target: RootDigest) -> Self {
        Self {
            generation,
            target,
            catalog: VerifiedReconciler::new(local.catalog, target.catalog),
            runs: VerifiedReconciler::new(local.runs, target.runs),
            live_stream_mutated: false,
        }
    }

    fn target_root(&self, domain: Domain) -> Hash {
        match domain {
            Domain::Catalog => self.target.catalog,
            Domain::Runs => self.target.runs,
        }
    }

    fn reconciler_mut(&mut self, domain: Domain) -> &mut VerifiedReconciler {
        match domain {
            Domain::Catalog => &mut self.catalog,
            Domain::Runs => &mut self.runs,
        }
    }

    fn initial_probes(&self) -> Vec<PhoneUp> {
        let mut ups = Vec::new();
        for (domain, rec) in
            [(Domain::Catalog, &self.catalog), (Domain::Runs, &self.runs)]
        {
            let prefixes = rec.initial_probes();
            if !prefixes.is_empty() {
                ups.push(PhoneUp::MerkleProbe {
                    generation: self.generation,
                    domain,
                    target_root: self.target_root(domain),
                    prefixes,
                });
            }
        }
        ups
    }

    /// Every request this session still waits on, to ask again when the
    /// host repeats the heartbeat it is pinned to.
    fn outstanding_requests(&self) -> Vec<PhoneUp> {
        let mut ups = Vec::new();
        for (domain, rec) in
            [(Domain::Catalog, &self.catalog), (Domain::Runs, &self.runs)]
        {
            let (prefixes, keys) = rec.outstanding();
            let target_root = self.target_root(domain);
            if !prefixes.is_empty() {
                ups.push(PhoneUp::MerkleProbe {
                    generation: self.generation,
                    domain,
                    target_root,
                    prefixes,
                });
            }
            if !keys.is_empty() {
                ups.push(PhoneUp::MerkleFetch {
                    generation: self.generation,
                    domain,
                    target_root,
                    keys,
                });
            }
        }
        ups
    }

    fn is_converged(&self) -> bool {
        self.catalog.is_converged() && self.runs.is_converged()
    }

    fn finish(self) -> Result<ClassBMerkle, heiko_crdt::MerkleVerifyError> {
        Ok(ClassBMerkle {
            catalog: self.catalog.finish()?,
            runs: self.runs.finish()?,
        })
    }
}

/// What one Merkle answer did to the staged reconcile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MerkleOutcome {
    /// For no reconcile in progress, or a generation or root it is not
    /// pinned to: dropped.
    #[default]
    Stale,
    /// Verified and staged; the reconcile goes on.
    Progressed,
    /// Completed a coherent generation, now the visible replica.
    Published,
    /// Failed verification or decoding: the staged candidate is dropped
    /// and the visible replica untouched.
    Rejected,
}

/// Output of applying a host [`HostUpdate::MerkleReply`] or
/// [`HostUpdate::MerklePut`] on a phone workspace.
#[derive(Debug, Default)]
pub struct MerkleReplyApplied {
    pub outcome: MerkleOutcome,
    /// Follow-up [`PhoneUp::MerkleProbe`] / [`PhoneUp::MerkleFetch`] messages
    /// to send back to the host.
    pub ups: Vec<PhoneUp>,
    /// Derived [`WorkspaceEvent`]s produced when an atomic generation published.
    pub events: Vec<WorkspaceEvent>,
    /// Whether an atomic coherent generation was published to local state.
    pub mutated: bool,
}

struct NavigationEntry {
    route: Route,
    /// Issue numbers, drafts and plugin pages are local to this owner.
    owner: OwnerId,
}

/// The workspace's state without a toolkit (see the module's docs).
pub struct HeadlessWorkspace {
    /// What every interface of one heiko shows alike.
    pub synced: Synced,
    /// This device's hybrid logical clock, for its Class A edits.
    hlc: HlcClock,
    route: Route,
    back_stack: Vec<NavigationEntry>,
    /// Which device's tabs these are: [`DESKTOP`] or [`PHONE`].
    tabs_of: &'static str,
    /// What onboarding knows: the forge's repositories and the clones.
    pub setup: Setup,
    /// True when the active setup flow was opened for repository import
    /// (`pick_repos` / `Repos` / `Cloning`) rather than first-launch
    /// onboarding.
    setup_import: bool,
    pub pairing: Pairing,
    /// Replies of each run the person has seen on this device.
    seen_replies: HashMap<RunId, usize>,
    /// The active workspace.
    pub owner: OwnerId,
    pub fields: WorkspaceFields,
    /// The text last loaded into or read from the composer for the
    /// loaded draft key: what tells a local edit from a remote one.
    composer_draft_shown: String,
    /// The collaborative draft key the composer holds.
    composer_draft_key_loaded: Option<String>,
    /// Active staged Class B Merkle reconciliation session, if any.
    merkle_session: Option<ClassBReconcileSession>,
    /// Highest host Class B generation confirmed/published on this replica.
    confirmed_generation: u64,
    /// The new runs this interface asked for that the host has not
    /// started (issue #102).
    pub launches: Launches,
    /// The New Run request that may still take the composer to its reply.
    composer_launch_to_open: Option<crate::RequestId>,
    /// The personal composer is the only source of a new checkout.
    new_work: Option<NewWork>,
}

#[derive(Debug, Clone, Default)]
struct NewWork {
    issue: Option<String>,
    checkout: Option<RepoId>,
}

impl HeadlessWorkspace {
    /// A workspace on the default personal board, with nothing from the host
    /// yet, whose Class A edits carry `replica`.
    pub fn new(replica: ReplicaId) -> Self {
        Self::at(replica, Route::board())
    }

    fn at(replica: ReplicaId, route: Route) -> Self {
        let mut workspace = Self {
            synced: Synced::default(),
            hlc: HlcClock::new(replica),
            route,
            back_stack: Vec::new(),
            tabs_of: DESKTOP,
            setup: Setup::default(),
            setup_import: false,
            pairing: Pairing::default(),
            seen_replies: HashMap::new(),
            owner: OwnerId::Personal,
            fields: WorkspaceFields::default(),
            composer_draft_shown: String::new(),
            composer_draft_key_loaded: None,
            merkle_session: None,
            confirmed_generation: 0,
            launches: Launches::default(),
            composer_launch_to_open: None,
            new_work: None,
        };
        workspace.composer_draft_key_loaded = workspace.composer_draft_key();
        workspace
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    /// The screens [`Self::go_back`] returns through, the latest last.
    pub fn back_stack(&self) -> impl ExactSizeIterator<Item = &Route> {
        self.back_stack.iter().map(|entry| &entry.route)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    /// The replica id this device's Class A edits carry.
    pub fn replica(&self) -> ReplicaId {
        self.hlc.replica()
    }

    /// This device's monotonic hybrid logical clock.
    pub fn hlc(&self) -> &HlcClock {
        &self.hlc
    }

    /// Snapshots this workspace into a [`PersistedReplica`] for atomic CBOR
    /// persistence (`replica.cbor`).
    pub fn persisted_replica(
        &self,
        host: Option<ReplicaId>,
    ) -> PersistedReplica {
        PersistedReplica::new(host, self.hlc, self.synced.clone())
    }

    /// Restore the offline clock and workspace, including the composer draft.
    pub fn restore_replica(
        &mut self,
        replica: PersistedReplica,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let PersistedReplica { hlc, synced, .. } = replica;
        self.hlc = hlc;
        self.synced = Synced::default();
        self.seen_replies.clear();
        self.owner = OwnerId::Personal;
        self.fields.composer.clear();
        self.composer_draft_shown.clear();
        self.composer_draft_key_loaded = None;
        self.merkle_session = None;
        self.confirmed_generation = 0;
        self.apply(&HostUpdate::Snapshot(Box::new(synced)), now)
            .events
    }

    /// A blank composer can stay open. Its draft, the navigation stack,
    /// checkout selection and all in-flight launches belong to the old host.
    pub(super) fn reset_for_host(&mut self) {
        let route = if matches!(self.route, Route::NewRun) {
            Route::NewRun
        } else {
            Route::board()
        };
        *self = Self::at(ReplicaId::random(), route);
    }

    /// Highest host Class B generation confirmed or atomically published on
    /// this workspace.
    pub fn confirmed_generation(&self) -> u64 {
        self.confirmed_generation
    }

    /// The host Class B generation a staged reconcile is pinned to, while
    /// one is in progress.
    pub fn reconciling_generation(&self) -> Option<u64> {
        self.merkle_session
            .as_ref()
            .map(|session| session.generation)
    }

    /// Computes this phone workspace's BLAKE3 [`RootDigest`] over Class A CRDT
    /// state and the Class B catalog and session maps.
    pub fn root_digest(&self) -> RootDigest {
        ClassBMerkle::from_synced(&self.synced)
            .root_digest(&self.synced.crdt, &DotContext::new())
    }

    /// Compares this workspace's local [`RootDigest`] against a host
    /// `RootHeartbeat` pinned to `generation` and returns any [`PhoneUp`]
    /// anti-entropy requests needed to repair drifted Class A or Class B
    /// domains.
    pub fn reconcile_heartbeat(
        &mut self,
        generation: u64,
        host_root: &RootDigest,
    ) -> Vec<PhoneUp> {
        if generation < self.confirmed_generation {
            return Vec::new();
        }
        let local_merkle = ClassBMerkle::from_synced(&self.synced);
        let local_root =
            local_merkle.root_digest(&self.synced.crdt, &DotContext::new());
        let mut ups = Vec::new();
        if local_root.crdt_state != host_root.crdt_state {
            ups.push(PhoneUp::SyncClassA(Box::new(self.synced.crdt.clone())));
        }
        if local_root.catalog == host_root.catalog
            && local_root.runs == host_root.runs
        {
            self.confirmed_generation =
                self.confirmed_generation.max(generation);
            self.merkle_session = None;
            return ups;
        }
        if let Some(existing) = &self.merkle_session
            && existing.generation == generation
            && existing.target == *host_root
            && !existing.live_stream_mutated
        {
            // Keep the in-flight session for this exact generation/root
            // and ask again for what it still waits on: a repeated
            // heartbeat means the host has not moved, and a request lost
            // on the way would otherwise stall the session for good.
            ups.extend(existing.outstanding_requests());
            return ups;
        }
        let session =
            ClassBReconcileSession::new(local_merkle, generation, *host_root);
        ups.extend(session.initial_probes());
        self.merkle_session = Some(session);
        ups
    }

    fn matching_merkle_session(
        &mut self,
        generation: u64,
        domain: Domain,
        target_root: Hash,
    ) -> Option<&mut ClassBReconcileSession> {
        let session = self.merkle_session.as_mut()?;
        (session.generation == generation
            && session.target_root(domain) == target_root)
            .then_some(session)
    }

    /// Processes a host `MerkleReply` batch against the active generation-pinned
    /// staged reconciler. Replies from superseded generations or failing
    /// root-to-bytes verification are rejected without mutating visible state.
    pub fn apply_merkle_reply(
        &mut self,
        generation: u64,
        domain: Domain,
        target_root: Hash,
        answers: &[(NibblePrefix, NodeSummary)],
        now: u64,
    ) -> MerkleReplyApplied {
        let Some(session) =
            self.matching_merkle_session(generation, domain, target_root)
        else {
            return MerkleReplyApplied::default();
        };
        let step = match session.reconciler_mut(domain).apply_reply(answers) {
            Ok(step) => step,
            Err(_) => {
                self.merkle_session = None;
                return MerkleReplyApplied {
                    outcome: MerkleOutcome::Rejected,
                    ..MerkleReplyApplied::default()
                };
            }
        };
        let mut out = MerkleReplyApplied::default();
        if !step.next_probes.is_empty() {
            out.ups.push(PhoneUp::MerkleProbe {
                generation,
                domain,
                target_root,
                prefixes: step.next_probes,
            });
        }
        if !step.fetch_keys.is_empty() {
            out.ups.push(PhoneUp::MerkleFetch {
                generation,
                domain,
                target_root,
                keys: step.fetch_keys,
            });
        }
        let (outcome, events) = self.try_publish_merkle_session(now);
        out.outcome = outcome;
        out.mutated = outcome == MerkleOutcome::Published;
        out.events = events;
        out
    }

    /// Applies verified host leaf entries and/or oversize byte chunks from
    /// `MerklePut` to the active generation-pinned staged reconciler, publishing
    /// atomically once all Class B domains converge and decode cleanly.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_merkle_put(
        &mut self,
        generation: u64,
        domain: Domain,
        target_root: Hash,
        entries: Vec<(Vec<u8>, Vec<u8>)>,
        chunks: &[MerkleChunk],
        deleted: &[Vec<u8>],
        now: u64,
    ) -> MerkleReplyApplied {
        let Some(session) =
            self.matching_merkle_session(generation, domain, target_root)
        else {
            return MerkleReplyApplied::default();
        };
        if session
            .reconciler_mut(domain)
            .apply_put(&entries, chunks, deleted)
            .is_err()
        {
            self.merkle_session = None;
            return MerkleReplyApplied {
                outcome: MerkleOutcome::Rejected,
                ..MerkleReplyApplied::default()
            };
        }
        let (outcome, events) = self.try_publish_merkle_session(now);
        MerkleReplyApplied {
            outcome,
            ups: Vec::new(),
            events,
            mutated: outcome == MerkleOutcome::Published,
        }
    }

    fn try_publish_merkle_session(
        &mut self,
        now: u64,
    ) -> (MerkleOutcome, Vec<WorkspaceEvent>) {
        if !self
            .merkle_session
            .as_ref()
            .is_some_and(ClassBReconcileSession::is_converged)
        {
            return (MerkleOutcome::Progressed, Vec::new());
        }
        let session = self.merkle_session.take().expect("checked is_some");
        let session_generation = session.generation;
        if session_generation < self.confirmed_generation
            || session.live_stream_mutated
        {
            return (MerkleOutcome::Stale, Vec::new());
        }
        let Ok(merkle) = session.finish() else {
            return (MerkleOutcome::Rejected, Vec::new());
        };
        let Ok(rebuilt_synced) = merkle.to_synced(self.synced.crdt.clone())
        else {
            return (MerkleOutcome::Rejected, Vec::new());
        };
        let events = self
            .apply(&HostUpdate::Snapshot(Box::new(rebuilt_synced)), now)
            .events;
        self.confirmed_generation = session_generation;
        (MerkleOutcome::Published, events)
    }

    /// The replies of `run` the person has not seen: the run's pill.
    pub fn unread(&self, run: &RunView) -> usize {
        let seen = self.seen_replies.get(&run.id).copied().unwrap_or(0);
        replies(run).saturating_sub(seen)
    }

    pub fn owner_runs(&self) -> impl Iterator<Item = &RunView> {
        self.synced
            .runs
            .iter()
            .filter(|run| self.run_in_active_owner(run))
    }

    pub fn recent_runs(&self) -> impl Iterator<Item = &RunView> {
        self.owner_runs().take(6)
    }

    pub fn run_in_active_owner(&self, run: &RunView) -> bool {
        run.owner == self.owner
    }

    /// Whether `run` has unread replies waiting for attention in the active workspace.
    pub fn run_needs_attention(&self, run: &RunView) -> bool {
        if self.synced.is_closed(&run.id) {
            return false;
        }
        if !self.run_in_active_owner(run) {
            return false;
        }
        self.unread(run) > 0
    }

    /// A run route grants access only while that run belongs to this workspace.
    fn composer_run(&self) -> Option<&RunView> {
        match self.route() {
            Route::Run(_) => self.selected_client_run(),
            _ => None,
        }
    }

    /// Resolve text, image and slash-command submissions through one selection.
    pub fn composer_target(&self) -> Option<ComposerTarget<'_>> {
        if matches!(self.route(), Route::NewRun) {
            self.synced.catalog.owner(OwnerId::Personal)?;
            return Some(ComposerTarget::NewRun);
        }
        self.composer_run()
            .filter(|run| run.ending.is_none())
            .map(ComposerTarget::Reply)
    }

    pub fn run(&self, id: &RunId) -> Option<&RunView> {
        self.synced.runs.iter().find(|run| &run.id == id)
    }

    // What the host says.

    /// Applies what the host sent, at `now` on this device's clock.
    pub fn apply(&mut self, update: &HostUpdate, now: u64) -> Applied {
        self.apply_as(super::ReplicaRole::Computer, update, now)
    }

    /// Phones receive the computer's plugin results through the same reducer.
    pub fn apply_as(
        &mut self,
        role: super::ReplicaRole,
        update: &HostUpdate,
        now: u64,
    ) -> Applied {
        if let Some(session) = &mut self.merkle_session
            && !matches!(
                update,
                HostUpdate::ClassADelta(_)
                    | HostUpdate::RootHeartbeat { .. }
                    | HostUpdate::MerkleReply { .. }
                    | HostUpdate::MerklePut { .. }
                    | HostUpdate::Alert { .. }
                    | HostUpdate::RepositoryFinished { .. }
                    | HostUpdate::Change { .. }
                    | HostUpdate::Picture { .. }
                    | HostUpdate::Pictures { .. }
                    | HostUpdate::PluginReply { .. }
                    | HostUpdate::PluginFetched { .. }
            )
        {
            session.live_stream_mutated = true;
        }
        let known_runs = self.synced.runs.len();
        let out = self.synced.apply_as(role, &mut self.hlc, now, update);
        let mut events = Vec::new();
        match update {
            HostUpdate::Setup(update) => {
                self.setup.update(update.clone());
                if self.route == Route::Setup(SetupStep::Cloning)
                    && self.setup.finished()
                {
                    events.extend(self.leave_setup());
                }
            }
            HostUpdate::Catalog(_) => {
                events.extend(self.reconcile_owner());
            }
            HostUpdate::History(_) => {
                // What happened while heiko was closed is not news.
                for run in self.synced.runs.iter().skip(known_runs) {
                    self.seen_replies.insert(run.id.clone(), replies(run));
                }
            }
            HostUpdate::Snapshot(_) => {
                events.extend(self.reconcile_owner());
            }
            HostUpdate::Launched { request, view } => {
                if let Some(launch) = self.launches.started(*request)
                    && self.opens_launched(&launch)
                {
                    events.extend(self.navigate(Route::Run(view.id.clone())));
                }
            }
            HostUpdate::LaunchFailed { request, error } => {
                self.launches.failed(*request, error.clone());
            }
            _ => {}
        }
        if out.runs_shape_changed {
            events.extend(self.settle_replaced_runs());
        }
        self.mark_open_seen();
        self.sync_composer_draft();
        Applied {
            mirror_updates: out.mirror_updates,
            events,
        }
    }

    /// Asks the host for a new run in the active workspace, and clears
    /// the composer's draft, which the launch now holds (issue #102).
    /// The run opens when the host starts it, if the person is still on
    /// this workspace's New run screen then.
    /// It starts on the issue picked on this workspace's New run, which
    /// the launch takes.
    pub fn launch_new_run(
        &mut self,
        prompt: String,
        images: Vec<heiko_ai::message::ImageContent>,
        model: crate::models::ModelChoice,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let NewWork { issue, checkout } =
            self.new_work.take().unwrap_or_default();
        let mut events: Vec<WorkspaceEvent> =
            self.clear_composer_draft(now).into_iter().collect();
        let ask = LaunchAsk {
            checkout,
            prompt,
            model,
            source: Source::Composer { issue, images },
        };
        let (request, event) = self.launches.submit(ask);
        self.composer_launch_to_open = Some(request);
        events.push(event);
        events
    }

    /// The launch from the active workspace's issue detail, if awaiting an answer
    /// or available to retry. Composer launches have their own intent.
    pub fn issue_launch(&self, issue: &str) -> Option<&Launch> {
        if self.owner != OwnerId::Personal {
            return None;
        }
        self.launches.all().iter().find(|launch| {
            matches!(&launch.ask.source,Source::Issue(id) if id==issue)
        })
    }

    /// Starts a run from issue detail without consuming any composer draft.
    /// A repeated press waits on the original request or retries its failure.
    pub fn launch_issue(
        &mut self,
        issue: String,
        prompt: String,
        model: crate::models::ModelChoice,
    ) -> Vec<WorkspaceEvent> {
        if self.owner != OwnerId::Personal {
            return Vec::new();
        }
        if let Some(launch) = self.issue_launch(&issue) {
            return self.retry_launch(launch.request);
        }
        let ask = LaunchAsk {
            checkout: None,
            prompt,
            model,
            source: Source::Issue(issue),
        };
        vec![self.launches.submit(ask).1]
    }

    pub fn new_run_issue(&self) -> Option<&str> {
        self.new_work.as_ref()?.issue.as_deref()
    }

    pub fn new_run_checkout(&self) -> Option<&RepoId> {
        self.new_work.as_ref()?.checkout.as_ref()
    }

    fn edit_target(&mut self) -> &mut NewWork {
        self.keep_composing();
        self.new_work.get_or_insert_default()
    }

    pub fn select_new_run_checkout(&mut self, checkout: Option<RepoId>) {
        if self.new_run_checkout() != checkout.as_ref() {
            self.edit_target().checkout = checkout;
        }
    }

    pub fn select_new_run_issue(&mut self, issue: Option<String>) {
        if self.new_run_issue() != issue.as_deref() {
            self.edit_target().issue = issue;
        }
    }

    /// Keeps a pending run from taking over a composer the user has reused.
    pub fn keep_composing(&mut self) {
        self.composer_launch_to_open = None;
    }

    /// Sends the failed launch `request` again, as it was (issue #101).
    pub fn retry_launch(
        &mut self,
        request: crate::RequestId,
    ) -> Vec<WorkspaceEvent> {
        let can_open = self.route == Route::NewRun
            && self.fields.composer.text().is_empty()
            && self.new_work.as_ref().is_none_or(|work| {
                work.issue.is_none() && work.checkout.is_none()
            });
        let Some(launch) = self.launches.retry(request) else {
            return Vec::new();
        };
        if can_open && matches!(launch.ask.source, Source::Composer { .. }) {
            self.composer_launch_to_open = Some(request);
        }
        vec![launch.event()]
    }

    /// Takes the failed launch `request` back into the composer, at
    /// `now`, to edit (issue #101): its prompt goes after whatever the
    /// composer holds now, so a newer draft is never written over. The
    /// launch is answered: its issue is picked again unless another is
    /// picked now; its images are the caller's to put back.
    pub fn edit_launch(
        &mut self,
        request: crate::RequestId,
        now: u64,
    ) -> Option<(Launch, Option<WorkspaceEvent>)> {
        // Only into the composer of the launch's own New run screen.
        if !matches!(self.route, Route::NewRun) {
            return None;
        }
        let launch = self.launches.take_failed(request)?;
        let current = self.fields.composer.text().trim_end().to_owned();
        let text = if current.is_empty() {
            launch.ask.prompt.clone()
        } else if launch.ask.prompt.is_empty() {
            current
        } else {
            format!("{current}\n\n{}", launch.ask.prompt)
        };
        self.fields.composer.set_text(text);
        let event = self.composer_changed(now);
        // An explicit return to "No checkout" is a choice too.
        let target = self.new_work.get_or_insert_with(|| NewWork {
            issue: None,
            checkout: launch.ask.checkout.clone(),
        });
        if target.issue.is_none() {
            target.issue = launch.ask.issue().map(str::to_owned);
        }
        Some((launch, event))
    }

    /// Drops the failed launch `request`.
    pub fn dismiss_launch(
        &mut self,
        request: crate::RequestId,
    ) -> Option<Launch> {
        self.launches.take_failed(request)
    }

    /// Opens a correlated run only from the launch's original screen and owner.
    fn opens_launched(&self, launch: &Launch) -> bool {
        let same_screen = match (&self.route, &launch.ask.source) {
            (Route::NewRun, Source::Composer { .. }) => {
                self.composer_launch_to_open == Some(launch.request)
                    && self.fields.composer.text().is_empty()
            }
            (Route::Issue { issue }, Source::Issue(id)) => issue == id,
            _ => false,
        };
        same_screen && self.owner == OwnerId::Personal
    }

    /// Applies a run's event streamed on the computer that runs it.
    pub fn apply_streamed(&mut self, event: &RunEvent) -> AppliedUpdate {
        let out = self.synced.apply_event(event, super::ReplicaRole::Computer);
        self.mark_open_seen();
        out
    }

    /// Leave a missing run, keeping read positions until the device changes
    /// hosts. Incremental updates can restore a session after its siblings.
    fn settle_replaced_runs(&mut self) -> Vec<WorkspaceEvent> {
        if self.route.run().is_some_and(|id| self.run(id).is_none()) {
            self.back_stack.clear();
            self.route = Route::default_for(self.owner);
            return self.entered();
        }
        Vec::new()
    }

    // Navigation.

    /// Takes what the phone's pairing driver says. A pairing that finishes
    /// while a pairing step is open shows the computer it paired with.
    pub fn apply_pairing(
        &mut self,
        update: PairingUpdate,
    ) -> Vec<WorkspaceEvent> {
        let paired = matches!(update, PairingUpdate::Paired(_));
        self.pairing.update(update);
        if paired && matches!(self.route(), Route::Pair(_)) {
            self.navigate(Route::Pair(PairStep::Paired))
        } else {
            Vec::new()
        }
    }

    pub fn navigate(&mut self, route: Route) -> Vec<WorkspaceEvent> {
        // Only an agent has a home. Without one it is the board.
        let route = match route {
            Route::Home => Route::default_for(self.owner),
            route => route,
        };
        if route == self.route {
            return Vec::new();
        }
        self.push_route(route, self.owner)
    }

    fn push_route(
        &mut self,
        route: Route,
        owner: OwnerId,
    ) -> Vec<WorkspaceEvent> {
        self.back_stack.push(NavigationEntry {
            route: std::mem::replace(&mut self.route, route),
            owner: std::mem::replace(&mut self.owner, owner),
        });
        if self.back_stack.len() > BACK_STACK_DEPTH {
            self.back_stack.remove(0);
        }
        self.entered()
    }

    fn pop_route(&mut self) -> Route {
        let Some(previous) = self.back_stack.pop() else {
            return Route::default_for(self.owner);
        };
        self.owner = previous.owner;
        previous.route
    }

    /// Returns to the previous screen, or to the workspace's default route.
    pub fn go_back(&mut self) -> Vec<WorkspaceEvent> {
        self.route = self.pop_route();
        self.entered()
    }

    /// Returns from issue detail to the originating board or list. A direct
    /// link uses the default Board and replaces the detail in history.
    pub fn return_to_issues(&mut self) -> Vec<WorkspaceEvent> {
        while self
            .back_stack
            .last()
            .is_some_and(|entry| matches!(entry.route, Route::Issue { .. }))
        {
            self.back_stack.pop();
        }
        self.route = self
            .back_stack
            .pop_if(|entry| matches!(entry.route, Route::Issues { .. }))
            .filter(|entry| entry.owner == self.owner)
            .map_or_else(Route::board, |entry| entry.route);
        self.entered()
    }

    /// A phone tab starts its own history.
    pub fn switch_tab(&mut self, tab: Tab) -> Vec<WorkspaceEvent> {
        self.back_stack.clear();
        self.route = tab.into();
        self.entered()
    }

    // Tabs (ADR 0093).

    /// A paired phone works on the computer's state and has tabs of its
    /// own in it.
    pub fn use_phone_tabs(&mut self) {
        self.tabs_of = PHONE;
    }

    /// The open tabs, kept with the interface's saved state.
    pub fn tabs(&self) -> Tabs {
        Tabs::read(self.synced.ui_state.get(TABS, self.tabs_of))
    }

    /// Gives the open screen its tab, beside the one the person came from.
    /// `is_app` says whether an open plugin page is an app: the other
    /// pages, like settings, get no tab.
    pub fn settle_tab(
        &mut self,
        is_app: bool,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let thing = Thing::of(&self.route)?;
        let exists = match &thing {
            Thing::App { .. } => is_app,
            Thing::Run { .. } => {
                self.route.run().is_some_and(|run| self.run(run).is_some())
            }
        };
        let mut tabs = self.tabs();
        if !exists || tabs.contains(&thing) {
            return None;
        }
        let from = self
            .back_stack
            .last()
            .and_then(|entry| Thing::of(&entry.route));
        tabs.open(thing, from.as_ref());
        Some(self.save_tabs(&tabs, now))
    }

    /// A computer shows what a run changed in the run's tab: `beside` its
    /// session, or alone where both do not fit. The way back does not lead
    /// to the same tab again.
    pub fn open_change_tab(
        &mut self,
        beside: bool,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let Route::PullRequest(run) = &self.route else {
            return Vec::new();
        };
        self.route = Route::Run(run.clone());
        self.back_stack
            .pop_if(|entry| Thing::of(&entry.route) == Thing::of(&self.route));
        let mut events: Vec<_> =
            self.settle_tab(false, now).into_iter().collect();
        events.extend(self.show_half(TabSize::Thing, beside, now));
        events
    }

    /// Shows the half `half` of the tab on show, `beside` the other one or
    /// alone where both do not fit.
    pub fn show_half(
        &mut self,
        half: TabSize,
        beside: bool,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let thing = Thing::of(&self.route)?;
        let size = self.tabs().size(&thing)?;
        let shown = if size == half {
            half
        } else if beside {
            TabSize::Both
        } else {
            half
        };
        self.resize_tab(&thing, shown, now)
    }

    /// Closes the tab of `thing`; its session goes on. The one on show
    /// makes room for the nearest tab whose thing `exists`, and the way
    /// back no longer leads to it.
    pub fn close_tab(
        &mut self,
        thing: &Thing,
        exists: impl Fn(&Thing) -> bool,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let mut tabs = self.tabs();
        if !tabs.contains(thing) {
            return Vec::new();
        }
        let next = tabs.close(thing, exists);
        let mut events = vec![self.save_tabs(&tabs, now)];
        self.back_stack
            .retain(|entry| Thing::of(&entry.route).as_ref() != Some(thing));
        if Thing::of(&self.route).as_ref() == Some(thing) {
            self.route = next.map_or_else(
                || Route::default_for(self.owner),
                |thing| thing.route(),
            );
            events.extend(self.entered());
        }
        events
    }

    /// How much of its tab `thing` takes from now on.
    pub fn resize_tab(
        &mut self,
        thing: &Thing,
        size: TabSize,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let mut tabs = self.tabs();
        tabs.resize(thing, size).then(|| self.save_tabs(&tabs, now))
    }

    fn save_tabs(&mut self, tabs: &Tabs, now: u64) -> WorkspaceEvent {
        let value = serde_json::json!(tabs);
        self.set_plugin_ui(TABS, self.tabs_of, Some(value), now)
    }

    /// What arriving on the route changes: the screen's owner is
    /// selected and open, an onboarding goal and a pairing under way end
    /// off their screens, the run on show is seen, and the composer
    /// holds the screen's draft.
    fn entered(&mut self) -> Vec<WorkspaceEvent> {
        let mut events = Vec::new();
        if let Some(owner) = self
            .screen_owner()
            .filter(|id| self.synced.catalog.owner(*id).is_some())
        {
            self.owner = owner;
        }
        if !matches!(self.route, Route::Setup(_)) {
            self.setup.reset();
            self.setup_import = false;
        } else if self.route == Route::Setup(SetupStep::Repos) {
            // Returning from progress ends this view of the prior requests.
            // Late results still update the catalog but cannot finish the next batch.
            if !self.setup.clones().is_empty() {
                self.setup.reset();
            }
            events.push(self.retry_repos());
        }
        let pairing = matches!(
            self.route,
            Route::Pair(PairStep::Scan | PairStep::Address | PairStep::Paired)
        );
        if !pairing && self.pairing.leave() {
            events.push(WorkspaceEvent::Pair(PairRequest::Cancel));
        }
        self.mark_open_seen();
        self.sync_composer_draft();
        events
    }

    /// The run on screen has nothing unread.
    fn mark_open_seen(&mut self) {
        if matches!(self.route, Route::Run(_))
            && let Some(run) = self.selected_client_run()
        {
            let (id, count) = (run.id.clone(), replies(run));
            self.seen_replies.insert(id, count);
        }
    }

    /// Marks all current replies of `id` in the active owner as seen on this
    /// device (for example when an agent's persistent chat is already visible
    /// in the desktop side panel).
    pub fn mark_run_seen(&mut self, id: &RunId) {
        if let Some(run) = self.owned_run(id) {
            let count = replies(run);
            self.seen_replies.insert(id.clone(), count);
        }
    }

    // Workspaces.

    /// The workspace the screen is about: a plugin's page of one, or the
    /// owner of the run it shows.
    fn screen_owner(&self) -> Option<OwnerId> {
        match self.route.owner() {
            Some(id) => id.parse().ok(),
            None => self
                .route
                .run()
                .and_then(|id| self.run(id))
                .map(|run| run.owner),
        }
    }

    fn reconcile_owner(&mut self) -> Vec<WorkspaceEvent> {
        let Some(owners) = self.synced.catalog.owners.as_ref() else {
            return Vec::new();
        };
        self.back_stack
            .retain(|entry| owners.get(entry.owner).is_some());
        let screen = self.screen_owner();
        let owner = screen.unwrap_or(self.owner);
        if screen.is_none()
            && owner == OwnerId::Personal
            && !owners.agents.is_empty()
        {
            self.owner = owners.default_owner();
            if self.route == Route::board() {
                self.route = Route::default_for(self.owner);
            }
            return Vec::new();
        }
        if owners.get(owner).is_some() {
            self.owner = owner;
            return Vec::new();
        }
        // An issue under a retired identity is never another workspace's issue.
        self.owner = owners.default_owner();
        self.route = Route::default_for(self.owner);
        self.entered()
    }

    /// A stale route cannot direct actions to another owner.
    pub fn selected_client_run(&self) -> Option<&RunView> {
        self.owned_run(self.route.run()?)
    }

    /// Resolve an item link without leaving the current owner's workspace.
    pub fn owned_run(&self, id: &RunId) -> Option<&RunView> {
        self.run(id).filter(|run| self.run_in_active_owner(run))
    }

    pub fn open_active(&mut self, run: &RunId) -> Vec<WorkspaceEvent> {
        if !self
            .run(run)
            .is_some_and(|view| self.synced.catalog.owner(view.owner).is_some())
        {
            return Vec::new();
        }
        self.navigate(Route::Run(run.clone()))
    }

    /// Hide a conversation on all devices. The session continues and
    /// remains available in Conversations.
    pub fn close_run(&mut self, run: &RunId, now: u64) -> WorkspaceEvent {
        let stamp = self.hlc.tick(heiko_crdt::WallNanos::from_nanos(now));
        let delta =
            self.synced
                .crdt
                .set_closed(run, true, self.hlc.replica(), stamp);
        WorkspaceEvent::Command(HostCommand::CloseRun {
            run: run.clone(),
            class_a: Some(ClassAEdit::new(stamp, delta)),
        })
    }

    pub fn select_owner(&mut self, id: OwnerId) -> Vec<WorkspaceEvent> {
        if self.synced.catalog.owner(id).is_none() {
            return Vec::new();
        }
        if self.screen_owner() == Some(id) {
            self.owner = id;
            self.sync_composer_draft();
            return Vec::new();
        }
        let default = Route::default_for(id);
        if self.route == Route::Home
            || matches!(self.route, Route::Issues { .. })
        {
            self.owner = id;
            self.route = default;
            self.entered()
        } else {
            self.push_route(default, id)
        }
    }

    // Onboarding.

    /// True when the current setup route belongs to a repository import flow
    /// rather than first-launch onboarding.
    pub fn is_setup_import(&self) -> bool {
        match self.route {
            Route::Setup(SetupStep::Repos | SetupStep::Cloning) => true,
            Route::Setup(SetupStep::Plugin(SetupPage {
                at: SetupAt::Forge,
                ..
            })) => self.setup_import,
            _ => false,
        }
    }

    fn next_onboarding_forge(
        &self,
        steps: &[PluginSetupStep],
    ) -> Option<SetupPage> {
        (!self.synced.catalog.pull_requests)
            .then(|| next_setup_page(steps, SetupAt::Forge, None))
            .flatten()
    }

    /// Opens onboarding at `step`, with no way back until it is done.
    pub fn start_setup(&mut self, step: SetupStep) -> Vec<WorkspaceEvent> {
        self.back_stack.clear();
        self.setup.reset();
        self.setup_import =
            matches!(step, SetupStep::Repos | SetupStep::Cloning);
        self.route = Route::Setup(step);
        self.entered()
    }

    pub fn start_setup_steps(
        &mut self,
        steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        if self.route != Route::Setup(SetupStep::Welcome) {
            return Vec::new();
        }
        self.setup_import = false;
        let next = next_setup_page(steps, SetupAt::Model, None)
            .or_else(|| self.next_onboarding_forge(steps))
            .or_else(|| next_setup_page(steps, SetupAt::Extension, None));
        self.continue_setup(next)
    }

    fn continue_setup(
        &mut self,
        next: Option<SetupPage>,
    ) -> Vec<WorkspaceEvent> {
        if let Some(page) = next {
            return self.navigate(Route::Setup(SetupStep::Plugin(page)));
        }
        self.back_stack.clear();
        self.route = Route::default_for(self.owner);
        self.entered()
    }

    pub fn plugin_setup_step_done(
        &mut self,
        plugin: &str,
        steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        self.advance_setup(plugin, steps, SetupOutcome::Connected)
    }

    pub fn skip_plugin_setup_step(
        &mut self,
        plugin: &str,
        steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        self.advance_setup(plugin, steps, SetupOutcome::Skipped)
    }

    fn advance_setup(
        &mut self,
        plugin: &str,
        steps: &[PluginSetupStep],
        outcome: SetupOutcome,
    ) -> Vec<WorkspaceEvent> {
        let Route::Setup(SetupStep::Plugin(page)) = self.route else {
            return Vec::new();
        };
        if page.plugin != plugin {
            return Vec::new();
        }
        let next = match page.at {
            SetupAt::Forge if self.setup_import => {
                return match outcome {
                    SetupOutcome::Connected => self.forge_signed_in(),
                    SetupOutcome::Skipped => self.leave_setup(),
                };
            }
            SetupAt::Forge => next_setup_page(steps, SetupAt::Extension, None),
            SetupAt::Model => {
                if matches!(outcome, SetupOutcome::Skipped)
                    && !self.synced.catalog.models.access.signed_in
                    && let Some(next) =
                        next_setup_page(steps, SetupAt::Model, Some(page))
                {
                    return self.continue_setup(Some(next));
                }
                self.next_onboarding_forge(steps).or_else(|| {
                    next_setup_page(steps, SetupAt::Extension, None)
                })
            }
            SetupAt::Extension => {
                next_setup_page(steps, SetupAt::Extension, Some(page))
            }
        };
        self.continue_setup(next)
    }

    /// An unrelated catalog update must never turn setup into a clone request.
    pub fn forge_signed_in(&mut self) -> Vec<WorkspaceEvent> {
        if self.setup_import
            && matches!(
                self.route,
                Route::Setup(SetupStep::Plugin(SetupPage {
                    at: SetupAt::Forge,
                    ..
                }))
            )
        {
            self.navigate(Route::Setup(SetupStep::Repos))
        } else {
            Vec::new()
        }
    }

    pub fn select_setup_step(
        &mut self,
        page: SetupPage,
        steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        if !matches!(
            self.route,
            Route::Setup(SetupStep::Plugin(SetupPage {
                at: SetupAt::Model,
                ..
            }))
        ) || page.at != SetupAt::Model
            || !steps.iter().any(|s| s.page == page && !s.disabled)
            || self.route == Route::Setup(SetupStep::Plugin(page))
        {
            return Vec::new();
        }
        self.route = Route::Setup(SetupStep::Plugin(page));
        self.entered()
    }

    /// Goes back to the screen an onboarding step was opened from.
    pub fn leave_setup(&mut self) -> Vec<WorkspaceEvent> {
        let mut route = self.pop_route();
        while let Route::Setup(_) = route {
            route = self.pop_route();
        }
        self.route = route;
        self.entered()
    }

    /// Importing from the catalog may first require a forge sign-in.
    pub fn pick_repos(
        &mut self,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        self.setup.reset();
        self.setup_import = true;
        let step = match next_setup_page(plugin_steps, SetupAt::Forge, None) {
            Some(page) if !self.synced.catalog.pull_requests => {
                SetupStep::Plugin(page)
            }
            _ => SetupStep::Repos,
        };
        self.navigate(Route::Setup(step))
    }

    pub fn retry_repos(&mut self) -> WorkspaceEvent {
        self.setup.update(SetupUpdate::ReposLoading);
        WorkspaceEvent::Command(HostCommand::RefreshRepos)
    }

    pub fn clone_selected(&mut self) -> Vec<WorkspaceEvent> {
        if self.route != Route::Setup(SetupStep::Repos) {
            return Vec::new();
        }
        let mut events = self.setup.begin_clones();
        if !events.is_empty() {
            events.extend(self.navigate(Route::Setup(SetupStep::Cloning)));
        }
        events
    }

    // The collaborative composer draft.

    /// The key of the draft the composer writes on this screen
    /// ([`crate::class_a::ClassAState::drafts`]); `None` where the
    /// composer does not show.
    ///
    /// - `Route::Run(run)` uses `draft.run.<run>`.
    /// - `Route::NewRun` uses `draft.new.personal`.
    /// - `Route::Issue { issue }` uses `draft.issue.<owner>.<issue>`.
    pub fn composer_draft_key(&self) -> Option<String> {
        match &self.route {
            Route::Run(_) => self
                .composer_run()
                .map(|run| format!("draft.run.{}", run.id)),
            Route::NewRun => Some("draft.new.personal".into()),
            Route::Issue { issue } => {
                Some(format!("draft.issue.{}.{issue}", self.owner))
            }
            _ => None,
        }
    }

    /// Loads the winning draft for the screen into the composer, when
    /// the screen changed or a merge changed the draft. It writes
    /// nothing back: what it loads is what [`Self::composer_changed`]
    /// then sees as shown, so a remote draft never echoes.
    pub fn sync_composer_draft(&mut self) {
        let key = self.composer_draft_key();
        let route_changed = key != self.composer_draft_key_loaded;
        if route_changed {
            self.keep_composing();
        }
        self.composer_draft_key_loaded = key;
        let target = self
            .composer_draft_key_loaded
            .as_deref()
            .and_then(|key| {
                self.synced.crdt.draft_value(COMPOSER_DRAFT_PLUGIN, key)
            })
            .flatten()
            .unwrap_or("")
            .to_owned();
        if !route_changed && target == self.composer_draft_shown {
            return;
        }
        self.composer_draft_shown = target.clone();
        if self.fields.composer.text() != target {
            self.keep_composing();
            self.fields.composer.set_text(target);
        }
    }

    /// Edits the composer with `edit`, at `now`, and records the edit in
    /// the draft ([`Self::composer_changed`]).
    pub fn edit_composer(
        &mut self,
        now: u64,
        edit: impl FnOnce(&mut TextFieldState),
    ) -> Option<WorkspaceEvent> {
        edit(&mut self.fields.composer);
        self.composer_changed(now)
    }

    /// The composer's text changed, at `now`: a text it was not last
    /// shown is a local edit, which goes into the screen's draft, and
    /// the host hears the edit's delta to pass on.
    pub fn composer_changed(&mut self, now: u64) -> Option<WorkspaceEvent> {
        let key = self.composer_draft_key()?;
        let text = self.fields.composer.text().to_owned();
        if text == self.composer_draft_shown {
            return None;
        }
        self.keep_composing();
        self.composer_draft_shown = text.clone();
        self.composer_draft_key_loaded = Some(key.clone());
        self.set_composer_draft(key, text, now)
    }

    /// The causal version of a composer draft, including edits on other devices.
    pub fn composer_draft_at(&self, key: &str) -> Option<&DraftSlot> {
        self.synced
            .crdt
            .drafts
            .get(&(COMPOSER_DRAFT_PLUGIN.to_owned(), key.to_owned()))
    }

    /// Clears a saved draft only if the submitted version still wins.
    pub fn clear_saved_composer_draft(
        &mut self,
        key: String,
        submitted: &DraftSlot,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        if self.composer_draft_at(&key) != Some(submitted) {
            return None;
        }
        // A peer may already have a newer edit that has yet to arrive.
        // Bind the clear to the saved revision so that edit can still win.
        let at = submitted.active.as_ref()?.last_edit;
        let delta = ClassAState {
            drafts: BTreeMap::from([(
                (COMPOSER_DRAFT_PLUGIN.to_owned(), key.clone()),
                DraftSlot::cleared(at),
            )]),
            ..ClassAState::default()
        };
        self.synced.crdt.join(delta.clone());
        let synced = &mut self.synced;
        synced.crdt.project_ui(&mut synced.ui_state);
        self.sync_composer_draft();
        Some(WorkspaceEvent::Command(HostCommand::Ui {
            event: UiEvent {
                plugin: COMPOSER_DRAFT_PLUGIN.to_owned(),
                key,
                value: None,
            },
            class_a: Some(ClassAEdit::new(
                self.hlc.tick(heiko_crdt::WallNanos::from_nanos(now)),
                delta,
            )),
        }))
    }

    /// Clears the screen's draft and composer field, as before a
    /// submission, so every device clears the draft without echoing.
    pub fn clear_composer_draft(&mut self, now: u64) -> Option<WorkspaceEvent> {
        let had_shown = !self.composer_draft_shown.is_empty();
        self.composer_draft_shown.clear();
        self.fields.composer.clear();
        let key = self.composer_draft_key()?;
        self.composer_draft_key_loaded = Some(key.clone());
        let had_text = had_shown
            || self
                .synced
                .crdt
                .draft_value(COMPOSER_DRAFT_PLUGIN, &key)
                .flatten()
                .is_some();
        if had_text {
            self.set_composer_draft(key, String::new(), now)
        } else {
            None
        }
    }

    /// Sets a plugin's UI key `(plugin, key)` to `value` at `now`, through
    /// the Class A CRDT, and returns the [`HostCommand::Ui`] carrying
    /// its delta. Written to the projected UI state alone, a value lost to
    /// an older one the CRDT still held (the computer's echo of an earlier
    /// write), the next time the CRDT was projected.
    pub fn set_plugin_ui(
        &mut self,
        plugin: impl Into<String>,
        key: impl Into<String>,
        value: Option<serde_json::Value>,
        now: u64,
    ) -> WorkspaceEvent {
        let event = UiEvent {
            plugin: plugin.into(),
            key: key.into(),
            value,
        };
        let stamp = self.hlc.tick(heiko_crdt::WallNanos::from_nanos(now));
        let delta = self.synced.crdt.set_ui(
            event.plugin.clone(),
            event.key.clone(),
            event.value.clone(),
            self.hlc.replica(),
            stamp,
        );
        self.synced.ui_state.apply(&event);
        let synced = &mut self.synced;
        synced.crdt.project_ui(&mut synced.ui_state);
        WorkspaceEvent::Command(HostCommand::Ui {
            event,
            class_a: Some(ClassAEdit::new(stamp, delta)),
        })
    }

    /// Writes `text` as the collaborative draft `(plugin, key)` at `now`,
    /// an empty string clearing it, and returns the causal Class A
    /// [`HostCommand::Ui`] delta; returns `None` when the draft already
    /// holds `text` so remote merges never echo.
    pub fn set_plugin_draft(
        &mut self,
        plugin: impl Into<String>,
        key: impl Into<String>,
        text: String,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let plugin = plugin.into();
        let key = key.into();
        let current = self
            .synced
            .crdt
            .draft_value(&plugin, &key)
            .flatten()
            .unwrap_or("");
        if current == text {
            return None;
        }
        self.write_draft(plugin, key, text, now)
    }

    /// Writes `text` as the draft `key`, an empty text clearing it, and
    /// returns the event carrying its delta; `None` when nothing changed.
    fn set_composer_draft(
        &mut self,
        key: String,
        text: String,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        self.write_draft(COMPOSER_DRAFT_PLUGIN.to_owned(), key, text, now)
    }

    fn write_draft(
        &mut self,
        plugin: String,
        key: String,
        text: String,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let value =
            (!text.is_empty()).then_some(serde_json::Value::String(text));
        let event = UiEvent {
            plugin: plugin.clone(),
            key: key.clone(),
            value: value.clone(),
        };
        let stamp = self.hlc.tick(heiko_crdt::WallNanos::from_nanos(now));
        let delta = self.synced.crdt.set_ui(
            plugin,
            key,
            value,
            self.hlc.replica(),
            stamp,
        );
        let synced = &mut self.synced;
        synced.crdt.project_ui(&mut synced.ui_state);
        (!delta.is_empty()).then(|| {
            WorkspaceEvent::Command(HostCommand::Ui {
                event,
                class_a: Some(ClassAEdit::new(stamp, delta)),
            })
        })
    }
}

#[cfg(test)]
mod inbox_scope_tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::RepoId;

    use super::*;
    use crate::{
        catalog::{Catalog, OwnerCatalog, Repo},
        test_support::{replica, run_id},
        view::{Item, RunStatus},
    };

    #[test]
    fn saving_a_draft_preserves_a_delayed_peer_edit() {
        let key = "draft.new.owner".to_owned();
        let mut desktop = HeadlessWorkspace::new(replica(1));
        let mut phone = HeadlessWorkspace::new(replica(2));
        desktop
            .set_composer_draft(key.clone(), "Original".to_owned(), 10)
            .unwrap();
        let submitted = desktop.composer_draft_at(&key).unwrap().clone();
        phone.synced.crdt.join(desktop.synced.crdt.clone());
        phone
            .set_composer_draft(key.clone(), "Original and edit".to_owned(), 20)
            .unwrap();

        desktop
            .clear_saved_composer_draft(key.clone(), &submitted, 30)
            .unwrap();
        assert_eq!(desktop.composer_draft_at(&key).unwrap().as_str(), None);

        desktop.synced.crdt.join(phone.synced.crdt.clone());
        phone.synced.crdt.join(desktop.synced.crdt.clone());
        for workspace in [&desktop, &phone] {
            assert_eq!(
                workspace.composer_draft_at(&key).unwrap().as_str(),
                Some("Original and edit")
            );
        }
    }

    fn docbert() -> OwnerId {
        "agent-0199b283-f06a-722b-8c75-476700ee1001"
            .parse()
            .unwrap()
    }

    fn catalog_two_owners() -> Catalog {
        Catalog {
            owners: Some(OwnerCatalog::new([
                (OwnerId::Personal, "Heiko"),
                (docbert(), "Docbert"),
            ])),
            repos: vec![Repo {
                id: RepoId("repo-heiko".into()),
                ..Repo::new("heiko")
            }],
            ..Catalog::default()
        }
    }

    fn waiting_run(id: &str, owner: OwnerId, repo: Option<&str>) -> RunView {
        let mut run = RunView::new(run_id(id), id, "coder", "test");
        run.owner = owner;
        if let Some(repo_id) = repo {
            run.checkout = Some(RepoId(repo_id.into()));
        }
        run.status = RunStatus::Running;
        run.items.push(Item::Text("Waiting for reply".into()));
        run
    }

    #[test]
    fn home_without_an_agent_is_the_board() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::catalog(catalog_two_owners()), 1);
        ws.navigate(Route::Models);
        ws.navigate(Route::Home);
        assert_eq!(ws.route(), &Route::board());
        ws.select_owner(docbert());
        ws.navigate(Route::Models);
        ws.navigate(Route::Home);
        assert_eq!(ws.route(), &Route::Home);
    }

    #[test]
    fn back_restores_the_owner_of_the_issue_and_its_draft() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::catalog(catalog_two_owners()), 1);
        ws.navigate(Route::issue("is-7"));
        ws.edit_composer(2, |f| f.set_text("personal draft"))
            .unwrap();
        ws.select_owner(docbert());
        ws.navigate(Route::issue("is-7"));
        ws.edit_composer(3, |f| f.set_text("agent draft")).unwrap();
        ws.go_back();
        assert_eq!(ws.owner, docbert());
        assert_eq!(ws.route(), &Route::Home);
        assert_eq!(ws.fields.composer.text(), "");
        ws.go_back();
        assert_eq!(ws.route(), &Route::issue("is-7"));
        assert_eq!(ws.owner, OwnerId::Personal);
        assert_eq!(ws.fields.composer.text(), "personal draft");
    }

    #[test]
    fn opening_a_peer_run_preserves_the_owner_of_active_work_in_history() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::catalog(catalog_two_owners()), 1);
        ws.select_owner(OwnerId::Personal);
        ws.apply(
            &HostUpdate::Run(Box::new(waiting_run("peer", docbert(), None))),
            2,
        );
        ws.navigate(Route::Active);
        ws.open_active(&run_id("peer"));
        assert_eq!(ws.owner, docbert());
        assert_eq!(ws.route(), &Route::run_id("peer"));
        ws.go_back();
        assert_eq!(ws.route(), &Route::Active);
        assert_eq!(ws.owner, OwnerId::Personal);
    }

    #[test]
    fn selecting_an_unlisted_agent_keeps_the_screen_and_draft() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::catalog(catalog_two_owners()), 1);
        ws.navigate(Route::NewRun);
        ws.edit_composer(2, |f| f.set_text("a personal change"))
            .unwrap();
        let unknown = heiko_ui_plugin::agents::AgentId::allocate().scope();
        assert!(ws.select_owner(unknown).is_empty());
        assert_eq!(ws.owner, OwnerId::Personal);
        assert_eq!(ws.route(), &Route::NewRun);
        assert_eq!(ws.fields.composer.text(), "a personal change");
    }

    #[test]
    fn losing_an_owner_cannot_reinterpret_its_issue_as_personal() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::catalog(catalog_two_owners()), 1);
        ws.select_owner(docbert());
        ws.navigate(Route::issue("is-7"));
        ws.navigate(Route::issue("is-8"));
        let mut without_agent = catalog_two_owners();
        without_agent.owners.as_mut().unwrap().agents.clear();
        ws.apply(&HostUpdate::catalog(without_agent), 2);
        assert_eq!(ws.owner, OwnerId::Personal);
        assert_eq!(ws.route(), &Route::board());
        ws.go_back();
        assert_eq!(ws.route(), &Route::board());
    }

    #[test]
    fn matching_local_issue_numbers_keep_separate_drafts() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::Catalog(Box::new(catalog_two_owners())), 1);
        let open = |ws: &mut HeadlessWorkspace, id: OwnerId| {
            ws.select_owner(id);
            ws.navigate(Route::issue("is-4242"));
        };
        open(&mut ws, OwnerId::Personal);
        ws.edit_composer(2, |field| field.set_text("my private notes"))
            .unwrap();
        open(&mut ws, docbert());
        assert_eq!(ws.fields.composer.text(), "");
        ws.edit_composer(3, |field| field.set_text("Docbert draft"))
            .unwrap();
        open(&mut ws, OwnerId::Personal);
        assert_eq!(ws.fields.composer.text(), "my private notes");
    }

    #[test]
    fn sharing_a_repository_does_not_share_attention_counts() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::Catalog(Box::new(catalog_two_owners())), 1);
        ws.apply(
            &HostUpdate::Run(Box::new(waiting_run(
                "heiko-run",
                OwnerId::Personal,
                Some("repo-heiko"),
            ))),
            2,
        );
        ws.apply(
            &HostUpdate::Run(Box::new(waiting_run(
                "docbert-run",
                docbert(),
                Some("repo-heiko"),
            ))),
            3,
        );

        ws.select_owner(OwnerId::Personal);
        let waiting: Vec<&str> = ws
            .synced
            .runs
            .iter()
            .filter(|r| ws.run_needs_attention(r))
            .map(|r| r.id.0.as_ref())
            .collect();
        assert_eq!(waiting, vec!["heiko-run"]);

        ws.select_owner(docbert());
        let waiting: Vec<&str> = ws
            .synced
            .runs
            .iter()
            .filter(|r| ws.run_needs_attention(r))
            .map(|r| r.id.0.as_ref())
            .collect();
        assert_eq!(waiting, vec!["docbert-run"]);
    }

    #[hegel::test(test_cases = 100)]
    fn owner_scoped_attention_never_leaks_across_owners(tc: TestCase) {
        let mut ws = HeadlessWorkspace::new(replica(2));
        ws.apply(&HostUpdate::Catalog(Box::new(catalog_two_owners())), 1);
        let heiko_has_run = tc.draw(gs::booleans());
        let docbert_has_run = tc.draw(gs::booleans());
        if heiko_has_run {
            ws.apply(
                &HostUpdate::Run(Box::new(waiting_run(
                    "r-heiko",
                    OwnerId::Personal,
                    Some("repo-heiko"),
                ))),
                2,
            );
        }
        if docbert_has_run {
            ws.apply(
                &HostUpdate::Run(Box::new(waiting_run(
                    "r-docbert",
                    docbert(),
                    Some("repo-heiko"),
                ))),
                3,
            );
        }

        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
        for _ in 0..steps {
            if tc.draw(gs::booleans()) {
                ws.select_owner(OwnerId::Personal);
            } else {
                ws.select_owner(docbert());
            }

            let active = ws.owner;
            for run in &ws.synced.runs {
                if ws.run_needs_attention(run) {
                    assert_eq!(run.owner, active);
                }
            }
        }
    }
}

/// A plugin's UI writes go through the Class A CRDT (the MCP editor that
/// closed as the person typed in it).
#[cfg(test)]
mod plugin_ui_tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        class_a::ClassAState,
        test_support::{hlc_stamp, replica},
    };

    const PLUGIN: &str = "heiko-mcp";

    /// The computer's echo of an earlier write: `key` set to `value` at
    /// `nanos` by another replica.
    fn echo(key: &str, value: Option<Value>, nanos: u64) -> HostUpdate {
        let mut host = ClassAState::new();
        let delta =
            host.set_ui(PLUGIN, key, value, replica(9), hlc_stamp(9, nanos));
        HostUpdate::ClassADelta(Box::new(delta))
    }

    fn shown(ws: &HeadlessWorkspace, key: &str) -> Option<Value> {
        ws.synced.ui_state.get(PLUGIN, key).cloned()
    }

    /// The editor opened after the computer echoed it closed stays open
    /// when a draft is typed: the echo is older than the opening.
    #[test]
    fn an_older_echo_never_closes_what_was_opened_since() {
        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&echo("editor", None, 1_000), 1);
        let opened =
            ws.set_plugin_ui(PLUGIN, "editor", Some(json!({})), 2_000_000_000);
        assert!(matches!(
            opened,
            WorkspaceEvent::Command(HostCommand::Ui {
                class_a: Some(_),
                ..
            })
        ));
        ws.set_plugin_draft(
            PLUGIN,
            "mcp-entry.draft",
            "{}".into(),
            3_000_000_000,
        );
        assert_eq!(shown(&ws, "editor"), Some(json!({})));
    }

    /// Local writes, drafts and older echoes in any order: what shows is
    /// the last local write.
    #[hegel::test(test_cases = 150)]
    fn the_last_local_write_shows_whatever_older_echoes_arrive(tc: TestCase) {
        let mut ws = HeadlessWorkspace::new(replica(1));
        let mut last: Option<Value> = None;
        let mut wrote = false;
        let mut now: u64 = 1_000_000_000;
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));
        for _ in 0..steps {
            now += 1_000_000_000;
            match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => {
                    let value = tc
                        .draw(gs::booleans())
                        .then(|| json!(tc.draw(gs::integers::<u8>())));
                    ws.set_plugin_ui(PLUGIN, "editor", value.clone(), now);
                    last = value;
                    wrote = true;
                }
                1 => {
                    let n = tc.draw(gs::integers::<u8>());
                    ws.set_plugin_draft(
                        PLUGIN,
                        "mcp-entry.draft",
                        n.to_string(),
                        now,
                    );
                }
                _ => {
                    let value = tc.draw(gs::booleans()).then(|| json!("stale"));
                    // Echoed before anything this replica wrote.
                    ws.apply(&echo("editor", value, 1), now);
                }
            }
            if wrote {
                assert_eq!(shown(&ws, "editor"), last);
            }
        }
    }

    #[test]
    fn mark_run_seen_clears_active_owner_unread_without_touching_other_owners()
    {
        use crate::view::Item;

        let mut ws = HeadlessWorkspace::new(replica(1));
        let mut run = RunView::new(
            RunId("milo-chat".into()),
            "Plan trip",
            "coder",
            "gpt-5",
        );
        run.owner = OwnerId::Personal;
        run.items.push(Item::Text("First reply".into()));
        run.items.push(Item::TurnEnd { turn: 1 });
        ws.apply(&HostUpdate::Run(Box::new(run)), 1);
        assert_eq!(ws.unread(&ws.synced.runs[0]), 1);
        assert!(ws.run_needs_attention(&ws.synced.runs[0]));

        ws.mark_run_seen(&RunId("milo-chat".into()));
        assert_eq!(ws.unread(&ws.synced.runs[0]), 0);
        assert!(!ws.run_needs_attention(&ws.synced.runs[0]));

        // A later reply makes it unread again until seen.
        ws.synced.runs[0]
            .items
            .push(Item::Text("Second reply".into()));
        ws.synced.runs[0].items.push(Item::TurnEnd { turn: 2 });
        assert_eq!(ws.unread(&ws.synced.runs[0]), 1);
        assert!(ws.run_needs_attention(&ws.synced.runs[0]));
    }

    #[hegel::test(test_cases = 100)]
    fn mark_run_seen_clears_unread_until_a_newer_reply_arrives(tc: TestCase) {
        use crate::view::Item;

        let mut ws = HeadlessWorkspace::new(replica(1));
        let id = RunId("agent-chat".into());
        let run = RunView::new(id.clone(), "Chat", "coder", "gpt-5");
        ws.apply(&HostUpdate::Run(Box::new(run)), 1);
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
        let mut total_replies = 0usize;
        let mut seen = 0usize;
        for step in 0..steps {
            if tc.draw(gs::booleans()) {
                total_replies += 1;
                ws.synced.runs[0]
                    .items
                    .push(Item::Text(format!("reply {step}")));
                ws.synced.runs[0].items.push(Item::TurnEnd {
                    turn: total_replies as u32,
                });
            } else {
                ws.mark_run_seen(&id);
                seen = total_replies;
            }
            let expected = total_replies.saturating_sub(seen);
            assert_eq!(ws.unread(&ws.synced.runs[0]), expected);
            assert_eq!(
                ws.run_needs_attention(&ws.synced.runs[0]),
                expected > 0
            );
        }
    }

    #[test]
    fn reconcile_owner_defaults_to_ceo_agent_and_keeps_persisted_personal_runs_readable()
     {
        let ceo = heiko_ui_plugin::agents::AgentId::allocate();
        let billing = heiko_ui_plugin::agents::AgentId::allocate();
        let catalog = crate::catalog::Catalog {
            owners: Some(crate::catalog::OwnerCatalog::new([
                (OwnerId::Personal, "Personal"),
                (billing.scope(), "billing"),
                (ceo.scope(), "ceo"),
            ])),
            ..crate::catalog::Catalog::default()
        };

        let mut ws = HeadlessWorkspace::new(replica(1));
        ws.apply(&HostUpdate::catalog(catalog.clone()), 1);
        assert_eq!(ws.owner, ceo.scope());

        // A legacy persisted run owned by OwnerId::Personal still opens cleanly.
        let mut legacy = RunView::new(
            RunId("legacy-personal".into()),
            "Old personal chat",
            "coder",
            "gpt-5",
        );
        legacy.owner = OwnerId::Personal;
        ws.apply(&HostUpdate::History(vec![legacy]), 2);
        ws.open_active(&RunId("legacy-personal".into()));
        assert_eq!(ws.owner, OwnerId::Personal);
        ws.apply(&HostUpdate::catalog(catalog), 3);
        assert_eq!(ws.owner, OwnerId::Personal);
    }
}

#[cfg(test)]
mod tab_tests {
    use hegel::{TestCase, generators as gs};

    use super::*;
    use crate::{
        catalog::{Catalog, OwnerCatalog},
        test_support::{replica, run_id},
    };

    fn agent() -> OwnerId {
        "agent-0199b283-f06a-722b-8c75-476700ee1001"
            .parse()
            .unwrap()
    }

    fn app(name: &str) -> Route {
        let Route::Plugin { plugin, page, .. } =
            Route::plugin_page("apps", "app")
        else {
            unreachable!()
        };
        Route::Plugin {
            plugin,
            page,
            params: [("owner", agent().to_string()), ("app", name.into())]
                .map(|(key, value)| (key.to_owned(), value))
                .into(),
        }
    }

    fn workspace() -> HeadlessWorkspace {
        let mut ws = HeadlessWorkspace::new(replica(1));
        let catalog = Catalog {
            owners: Some(OwnerCatalog::new([
                (OwnerId::Personal, "Heiko"),
                (agent(), "Docbert"),
            ])),
            ..Catalog::default()
        };
        ws.apply(&HostUpdate::catalog(catalog), 1);
        for id in ["a", "b"] {
            let run = RunView::new(run_id(id), id, "coder", "test");
            ws.apply(&HostUpdate::Run(Box::new(run)), 1);
        }
        ws
    }

    /// What the window does on every change of screen.
    fn go(ws: &mut HeadlessWorkspace, route: Route, now: u64) {
        let is_app =
            matches!(&route, Route::Plugin { page, .. } if page == "app");
        ws.navigate(route);
        ws.settle_tab(is_app, now);
    }

    fn open(ws: &HeadlessWorkspace) -> Vec<Route> {
        ws.tabs().iter().map(Thing::route).collect()
    }

    #[test]
    fn apps_and_runs_get_a_tab_and_other_screens_do_not() {
        let mut ws = workspace();
        go(&mut ws, app("crm"), 2);
        go(&mut ws, Route::run_id("a"), 3);
        go(&mut ws, Route::plugin_page("memory", "notes"), 4);
        go(&mut ws, Route::Models, 5);
        go(&mut ws, Route::run_id("missing"), 6);
        go(&mut ws, Route::pull_request("a"), 7);
        assert_eq!(open(&ws), [app("crm"), Route::run_id("a")]);
    }

    #[test]
    fn a_change_opens_in_the_tab_of_its_session() {
        let mut ws = workspace();
        go(&mut ws, Route::Models, 2);
        go(&mut ws, Route::run_id("a"), 3);
        let a = Thing::of(&Route::run_id("a")).unwrap();
        ws.resize_tab(&a, TabSize::Session, 4);
        ws.navigate(Route::pull_request("a"));
        ws.open_change_tab(true, 5);
        assert_eq!(ws.route(), &Route::run_id("a"));
        assert_eq!(ws.tabs().size(&a), Some(TabSize::Both));
        ws.navigate(Route::pull_request("a"));
        ws.open_change_tab(false, 6);
        assert_eq!(ws.tabs().size(&a), Some(TabSize::Thing));
        ws.go_back();
        assert_eq!(ws.route(), &Route::Models);
    }

    #[test]
    fn closing_the_tab_on_show_opens_its_neighbour_with_its_owner() {
        let mut ws = workspace();
        go(&mut ws, app("crm"), 2);
        go(&mut ws, Route::run_id("a"), 3);
        assert_eq!(ws.owner, OwnerId::Personal);
        let run = Thing::of(&Route::run_id("a")).unwrap();
        ws.close_tab(&run, |_| true, 4);
        assert_eq!(ws.route(), &app("crm"));
        assert_eq!(ws.owner, agent());
        assert!(ws.run(&run_id("a")).is_some());
        let crm = Thing::of(&app("crm")).unwrap();
        ws.close_tab(&crm, |_| true, 5);
        assert_eq!(ws.route(), &Route::Home);
        assert_eq!(open(&ws), []);
    }

    #[test]
    fn the_way_back_never_reopens_a_closed_tab() {
        let mut ws = workspace();
        go(&mut ws, Route::run_id("a"), 2);
        go(&mut ws, Route::run_id("b"), 3);
        go(&mut ws, Route::Models, 4);
        let b = Thing::of(&Route::run_id("b")).unwrap();
        ws.close_tab(&b, |_| true, 5);
        assert_eq!(ws.route(), &Route::Models);
        ws.go_back();
        assert_eq!(ws.route(), &Route::run_id("a"));
    }

    #[test]
    fn tabs_come_back_after_a_restart() {
        let mut ws = workspace();
        go(&mut ws, app("crm"), 2);
        go(&mut ws, Route::run_id("a"), 3);
        let crm = Thing::of(&app("crm")).unwrap();
        assert!(ws.resize_tab(&crm, TabSize::Session, 4).is_some());
        assert!(ws.resize_tab(&crm, TabSize::Session, 5).is_none());
        let mut next = HeadlessWorkspace::new(replica(2));
        let saved = ws.synced.crdt.clone();
        next.apply(&HostUpdate::ClassADelta(Box::new(saved)), 6);
        assert_eq!(next.tabs(), ws.tabs());
        assert_eq!(next.tabs().size(&crm), Some(TabSize::Session));
    }

    #[test]
    fn a_paired_phone_has_tabs_of_its_own() {
        let mut computer = workspace();
        go(&mut computer, app("crm"), 2);
        let mut phone = workspace();
        phone.use_phone_tabs();
        let shared = computer.synced.crdt.clone();
        phone.apply(&HostUpdate::ClassADelta(Box::new(shared)), 3);
        assert_eq!(open(&phone), []);
        go(&mut phone, Route::run_id("a"), 4);
        assert_eq!(open(&phone), [Route::run_id("a")]);
        let shared = phone.synced.crdt.clone();
        computer.apply(&HostUpdate::ClassADelta(Box::new(shared)), 5);
        assert_eq!(open(&computer), [app("crm")]);
    }

    #[test]
    fn a_hidden_half_shows_beside_the_other_where_both_fit() {
        let mut ws = workspace();
        go(&mut ws, app("crm"), 2);
        let crm = Thing::of(&app("crm")).unwrap();
        let mut show = |from, half, beside| {
            ws.resize_tab(&crm, from, 3);
            ws.show_half(half, beside, 4);
            ws.tabs().size(&crm).unwrap()
        };
        assert_eq!(show(TabSize::Thing, TabSize::Session, true), TabSize::Both);
        assert_eq!(
            show(TabSize::Both, TabSize::Session, false),
            TabSize::Session
        );
        assert_eq!(show(TabSize::Thing, TabSize::Thing, true), TabSize::Thing);
    }

    /// Whatever the person opens, closes or goes back to: an app or a run
    /// on show has a tab, each thing has at most one, and closing one
    /// leaves every session as it was.
    #[hegel::test(test_cases = 200)]
    fn the_thing_on_show_always_has_its_one_tab(tc: TestCase) {
        let mut ws = workspace();
        let screens = [
            app("crm"),
            app("sales"),
            Route::run_id("a"),
            Route::run_id("b"),
            Route::pull_request("b"),
            Route::board(),
            Route::Models,
            Route::plugin_page("memory", "notes"),
        ];
        let is_app = |route: &Route| matches!(route, Route::Plugin { page, .. } if page == "app");
        let steps = tc.draw(gs::integers::<usize>().max_value(30));
        for now in 2..steps as u64 + 2 {
            let at = tc.draw(gs::integers::<usize>().max_value(7));
            match tc.draw(gs::integers::<u8>().max_value(5)) {
                0 => {
                    ws.go_back();
                }
                1 | 2 => {
                    if let Some(thing) = Thing::of(&screens[at]) {
                        let had = ws.tabs().contains(&thing);
                        let before = ws.route().clone();
                        ws.close_tab(&thing, |_| true, now);
                        assert!(!ws.tabs().contains(&thing));
                        let left = Thing::of(&before) == Some(thing) && had;
                        assert_eq!(ws.route() != &before, left);
                    }
                }
                _ => {
                    ws.navigate(screens[at].clone());
                }
            }
            let beside = tc.draw(gs::booleans());
            let asked = match ws.route() {
                Route::PullRequest(run) => Some(run.clone()),
                _ => None,
            };
            ws.open_change_tab(beside, now);
            if let Some(run) = asked {
                assert_eq!(ws.route(), &Route::Run(run));
                let size = ws.tabs().size(&Thing::of(ws.route()).unwrap());
                assert!(size == Some(TabSize::Thing) || beside);
                assert_ne!(size, Some(TabSize::Session));
            }
            let shown = ws.route().clone();
            ws.settle_tab(is_app(&shown), now);
            if tc.draw(gs::booleans()) {
                let half = if tc.draw(gs::booleans()) {
                    TabSize::Thing
                } else {
                    TabSize::Session
                };
                let size = |ws: &HeadlessWorkspace| {
                    ws.tabs().size(&Thing::of(ws.route())?)
                };
                let before = size(&ws);
                ws.show_half(half, beside, now);
                let after = size(&ws);
                assert_eq!(after.is_some(), before.is_some());
                if after.is_some() && before != Some(half) {
                    let both = beside.then_some(TabSize::Both);
                    assert_eq!(after, both.or(Some(half)));
                } else {
                    assert_eq!(after, before);
                }
            }
            let tabs = open(&ws);
            assert_eq!(ws.route(), &shown);
            if is_app(&shown) || shown.run().is_some() {
                let own = Thing::of(&shown).unwrap().route();
                assert_eq!(tabs.iter().filter(|t| **t == own).count(), 1);
            }
            assert!(tabs.iter().all(|t| is_app(t) || t.run().is_some()));
            assert_eq!(ws.synced.runs.len(), 2);
        }
    }
}
