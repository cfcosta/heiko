//! The workspace's state and transitions without a toolkit: what a view
//! written as a plain function of state (`fn view(s: &State, cx) -> El`)
//! reads, and the verbs it calls.
//!
//! [`HeadlessWorkspace`] mirrors what a frontend workspace keeps
//! and does for navigation, onboarding, the project switcher and the
//! collaborative composer draft. It never emits: every verb returns the
//! [`WorkspaceEvent`]s the host should carry out. Text fields are
//! [`TextFieldState`]s, which hold their text and selection as data.

use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::{
    Hash,
    JoinSemilattice,
    dot::{DotContext, HlcClock, ReplicaId},
    egwalker::DraftSlot,
    merkle::{NibblePrefix, NodeSummary, RootDigest},
    sync::{Domain, MerkleChunk, VerifiedReconciler},
};
use heiko_ui_client::release::{Notice, NoticeHistory};
use heiko_ui_plugin::{
    ProjectId,
    UiEvent,
    points::SetupAt,
    wire::{Built, ViewKey},
};

use super::{
    AddTo,
    AppliedEvent,
    ClassAStamp,
    NEW_RUN_PLACEHOLDER,
    RunFlows,
    SetupGoal,
    WorkspaceEvent,
    replies,
    run_ui::RunUiTable,
};
use crate::{
    attention::{Attention, Facts, Status as AttentionStatus},
    class_a::{COMPOSER_DRAFT_PLUGIN, ClassAState, PersistedClassA},
    class_b::{ClassBMerkle, PersistedReplica},
    launch::{Launch, LaunchAsk, Launches},
    pairing::{PairRequest, PairStep, Pairing, PairingUpdate},
    phones::PhoneUp,
    project_workspace::{
        ProjectWorkspaceIntent,
        ProjectWorkspaceSnapshot,
        ProjectWorkspaceViewModel,
        ProjectWorkspaceViewState,
    },
    route::{Route, Tab},
    setup::{CloneState, RepoClone, Setup, SetupStep, SetupUpdate, Stage},
    ship::{ReviewShip, ShipFlows, ShipIntent, review_ship},
    update::HostUpdate,
    view::RunView,
};

/// Computes the [`Attention`] state for `run` from its [`RunView`] facts.
pub fn run_attention(run: &RunView) -> Attention {
    let facts = Facts {
        status: AttentionStatus::of(&run.status),
        turn: run.turn,
        asks: None,
        forecast: run.landing_forecast(),
        ending: run.ending.clone(),
        queued: None,
        main_conflicts: run
            .main_conflicts
            .as_ref()
            .map(|conflicts| conflicts.files.clone()),
    };
    Attention::of(&facts)
}

/// How many screens the way back remembers; older ones are forgotten.
pub const BACK_STACK_DEPTH: usize = 64;

/// A text field as data: its UTF-8 text, and a selection from `anchor`
/// to `cursor`, both byte offsets on character boundaries.
///
/// A single-line field strips line breaks from inserted text and treats
/// [`Self::move_vertical`] as a no-op returning `false`; a multiline
/// field keeps line breaks and moves vertically between `\n`-delimited
/// rows, clamping its character column to the target row's length.
/// Submitting hands over the trimmed non-empty text and clears the field
/// unless [`Self::keep_on_submit`] is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFieldState {
    text: String,
    cursor: usize,
    anchor: usize,
    placeholder: &'static str,
    multiline: bool,
    keep_on_submit: bool,
    secret: bool,
}

impl TextFieldState {
    /// An empty single-line field that clears on submit.
    pub fn new(placeholder: &'static str) -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            anchor: 0,
            placeholder,
            multiline: false,
            keep_on_submit: false,
            secret: false,
        }
    }

    /// A field that takes new lines, for prompts.
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// A field that keeps its text on submit, as a form's fields do.
    pub fn keep_on_submit(mut self) -> Self {
        self.keep_on_submit = true;
        self
    }

    /// A field for a secret, which a view draws as dots.
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn placeholder(&self) -> &'static str {
        self.placeholder
    }

    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    pub fn keeps_text_on_submit(&self) -> bool {
        self.keep_on_submit
    }

    pub fn is_secret(&self) -> bool {
        self.secret
    }

    /// Where the caret is, as a UTF-8 byte offset.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Where the fixed end of the selection is, as a UTF-8 byte offset.
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// The selected bytes, start before end; empty when nothing is
    /// selected, at the caret.
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    /// Types or pastes `typed` over the selection, the caret after it;
    /// a single-line field strips line breaks (`\n` and `\r`).
    pub fn insert(&mut self, typed: &str) {
        if self.multiline || !typed.contains(['\n', '\r']) {
            self.replace_selection(typed);
        } else {
            let stripped: String = typed
                .chars()
                .filter(|&ch| ch != '\n' && ch != '\r')
                .collect();
            self.replace_selection(&stripped);
        }
    }

    /// Deletes the selection, else the character before the caret.
    pub fn backspace(&mut self) {
        if self.cursor == self.anchor {
            self.cursor = self.previous_boundary(self.cursor);
        }
        self.replace_selection("");
    }

    /// Deletes the selection, else the character after the caret.
    pub fn delete_forward(&mut self) {
        if self.cursor == self.anchor {
            self.cursor = self.next_boundary(self.cursor);
        }
        self.replace_selection("");
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    /// Moves the caret `delta` characters, left when negative; with
    /// `extend`, the selection's anchor stays. Without it, a step over
    /// a non-empty selection collapses it to that side first.
    pub fn move_horizontal(&mut self, delta: isize, extend: bool) {
        let back = delta < 0;
        for _ in 0..delta.unsigned_abs() {
            if !extend && self.cursor != self.anchor {
                let selection = self.selection();
                let to = if back { selection.start } else { selection.end };
                self.collapse_to(to);
                continue;
            }
            let to = if back {
                self.previous_boundary(self.cursor)
            } else {
                self.next_boundary(self.cursor)
            };
            self.cursor = to;
            if !extend {
                self.anchor = to;
            }
        }
    }

    /// Moves the caret `rows` lines down, up when negative, keeping its
    /// column in characters, clamped to the target line's length.
    /// Returns `false` without moving when there is no target line or
    /// the field is single-line, matching [`crate::input::TextInput`].
    pub fn move_vertical(&mut self, rows: isize, extend: bool) -> bool {
        if !self.multiline {
            return false;
        }
        let before = &self.text[..self.cursor];
        let row = before.matches('\n').count();
        let row_start = before.rfind('\n').map_or(0, |at| at + 1);
        let column = self.text[row_start..self.cursor].chars().count();
        let Some(target) = row.checked_add_signed(rows) else {
            return false;
        };
        let mut start = 0;
        let Some(line) =
            self.text.split('\n').enumerate().find_map(|(n, line)| {
                let found = (n == target).then_some((start, line));
                start += line.len() + 1;
                found
            })
        else {
            return false;
        };
        let (line_start, line) = line;
        let to = line_start
            + line
                .char_indices()
                .nth(column)
                .map_or(line.len(), |(at, _)| at);
        self.cursor = to;
        if !extend {
            self.anchor = to;
        }
        true
    }

    /// Replaces the text, placing the caret at its end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.collapse_to(self.text.len());
    }

    /// Replaces the text as a remote edit does: the selection moves with
    /// the text around it, through the shortest common-prefix and
    /// common-suffix change.
    pub fn replace_text_keeping_selection(&mut self, text: impl Into<String>) {
        let next = text.into();
        if next == self.text {
            return;
        }
        let (old_start, old_end, new_end) = changed_span(&self.text, &next);
        let map = |offset: usize| {
            if offset <= old_start {
                offset
            } else if offset >= old_end {
                offset - old_end + new_end
            } else {
                new_end
            }
        };
        self.cursor = map(self.cursor);
        self.anchor = map(self.anchor);
        self.text = next;
    }

    pub fn clear(&mut self) {
        self.set_text(String::new());
    }

    /// Enter: the trimmed text, which the field keeps only if
    /// [`Self::keep_on_submit`] is set; `None`, leaving the field
    /// untouched, when the text is blank.
    pub fn submit(&mut self) -> Option<String> {
        let text = self.text.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        if !self.keep_on_submit {
            self.clear();
        }
        Some(text)
    }

    fn replace_selection(&mut self, with: &str) {
        let selection = self.selection();
        self.text.replace_range(selection.clone(), with);
        self.collapse_to(selection.start + with.len());
    }

    fn collapse_to(&mut self, offset: usize) {
        self.cursor = offset;
        self.anchor = offset;
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text[..offset]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text[offset..]
            .chars()
            .next()
            .map_or(offset, |next| offset + next.len_utf8())
    }
}

/// The bytes of `old` that changed into `new`: where the change starts,
/// where it ends in `old`, and where it ends in `new`.
fn changed_span(old: &str, new: &str) -> (usize, usize, usize) {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(was, is)| was == is)
        .map(|(was, _)| was.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(was, is)| was == is)
        .map(|(was, _)| was.len_utf8())
        .sum();
    (prefix, old.len() - suffix, new.len() - suffix)
}

/// Every text field the workspace draws, with the placeholders and
/// behaviour [`super::Workspace::new`] gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFields {
    pub composer: TextFieldState,
    pub history_filter: TextFieldState,
    /// History's query box.
    pub query: TextFieldState,
    /// The search palette.
    pub search: TextFieldState,
    pub model_search: TextFieldState,
    /// A computer's typed address.
    pub pair_address: TextFieldState,
    /// This phone's name, as the computer lists it.
    pub phone_name: TextFieldState,
    pub repo_filter: TextFieldState,
    /// The first run's task, at onboarding's end.
    pub first_task: TextFieldState,
    pub pr_title: TextFieldState,
    pub reviewers: TextFieldState,
    pub github_issue_ref: TextFieldState,
    /// The name of the project being made.
    pub project_name: TextFieldState,
}

impl Default for WorkspaceFields {
    fn default() -> Self {
        let field = TextFieldState::new;
        Self {
            composer: field(NEW_RUN_PLACEHOLDER).multiline(),
            history_filter: field(
                "Filter by run, project, repository, model or stop",
            ),
            query: field("select … from runs").keep_on_submit(),
            search: field("Search runs, projects, actions").keep_on_submit(),
            model_search: field("Search models"),
            pair_address: field("100.84.12.7:7443").keep_on_submit(),
            phone_name: field("Phone").keep_on_submit(),
            repo_filter: field("Filter your repositories").keep_on_submit(),
            first_task: field(
                "Describe the task, for example: the retry loop ignores \
                 retry-after on 429s. Honor it and add tests.",
            )
            .multiline()
            .keep_on_submit(),
            pr_title: field("Title").keep_on_submit(),
            reviewers: field("@reviewer").keep_on_submit(),
            github_issue_ref: field("owner/repo#42").keep_on_submit(),
            project_name: field("Project name").keep_on_submit(),
        }
    }
}

/// A plugin's step of first-run setup, as onboarding's transitions need
/// it: the plugins' `points::SETUP` contributions, without what they
/// draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSetupStep {
    pub step: SetupStep,
    /// What the step bar calls it.
    pub title: String,
    /// Where it sits among setup's steps.
    pub at: SetupAt,
    /// Shown in the provider switcher but skipped by onboarding.
    pub disabled: bool,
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
/// isolated from [`HeadlessWorkspace::synced`] and [`HeadlessWorkspace::views`]
/// until all three Class B domains (`Catalog`, `Runs`, `Views`) converge to
/// the advertised `target` roots and decode cleanly.
struct ClassBReconcileSession {
    generation: u64,
    target: RootDigest,
    catalog: VerifiedReconciler,
    runs: VerifiedReconciler,
    views: VerifiedReconciler,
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
            views: VerifiedReconciler::new(local.views, target.views),
            live_stream_mutated: false,
        }
    }

    fn target_root(&self, domain: Domain) -> Hash {
        match domain {
            Domain::Catalog => self.target.catalog,
            Domain::Runs => self.target.runs,
            Domain::Views => self.target.views,
        }
    }

    fn reconciler_mut(&mut self, domain: Domain) -> &mut VerifiedReconciler {
        match domain {
            Domain::Catalog => &mut self.catalog,
            Domain::Runs => &mut self.runs,
            Domain::Views => &mut self.views,
        }
    }

    fn initial_probes(&self) -> Vec<PhoneUp> {
        let mut ups = Vec::new();
        for (domain, rec) in [
            (Domain::Catalog, &self.catalog),
            (Domain::Runs, &self.runs),
            (Domain::Views, &self.views),
        ] {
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
        for (domain, rec) in [
            (Domain::Catalog, &self.catalog),
            (Domain::Runs, &self.runs),
            (Domain::Views, &self.views),
        ] {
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
        self.catalog.is_converged()
            && self.runs.is_converged()
            && self.views.is_converged()
    }

    fn finish(self) -> Result<ClassBMerkle, heiko_crdt::MerkleVerifyError> {
        Ok(ClassBMerkle {
            catalog: self.catalog.finish()?,
            runs: self.runs.finish()?,
            views: self.views.finish()?,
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
    /// Issues routes are scoped to the project selected when they were shown.
    issues_project: Option<ProjectId>,
}

/// The workspace's state without a toolkit (see the module's docs).
pub struct HeadlessWorkspace {
    client_release: NoticeHistory,
    client_release_host: Option<ReplicaId>,
    client_graph: crate::client_graph_replica::Replica,
    pub(super) client_peer: Option<heiko_remote::outbox::ClientScope>,
    /// What every interface of one heiko shows alike.
    pub synced: crate::client_navigation::WorkspaceReplica,
    pub(crate) navigation: std::sync::Mutex<crate::client_navigation::Cache>,
    /// Cached ADR 0046 plugin views replicated from the host (Class B `views`).
    pub views: BTreeMap<ViewKey, Built>,
    /// Each run's resume and steering flow, which [`crate::workspace::Synced`]'s reducers
    /// move.
    flows: RunFlows,
    /// This device's hybrid logical clock, for its Class A edits.
    hlc: HlcClock,
    route: Route,
    back_stack: Vec<NavigationEntry>,
    /// What onboarding knows: the forge's repositories and the clones.
    pub setup: Setup,
    /// Whether the host heard that first-run setup ended
    /// ([`WorkspaceEvent::SetupFinished`]), which it hears once.
    setup_finished: bool,
    /// Why an onboarding step was opened from the app, if it was.
    pub setup_goal: Option<SetupGoal>,
    /// The project the repositories being added go into.
    pub adding_to: AddTo,
    /// Progress of the current add-to-existing-project batch.
    pub project_add_clones: Vec<RepoClone>,
    project_clone_requests: Option<BTreeMap<String, uuid::Uuid>>,
    pub pairing: Pairing,
    /// Each run's device-local presentation: here, the replies seen.
    run_ui: RunUiTable,
    /// The projects the sidebar or a phone's list shows open.
    pub open_projects: HashSet<ProjectId>,
    /// The project the switcher has selected.
    pub project: Option<ProjectId>,
    /// Whether the switcher's menu is open.
    pub switcher_open: bool,
    /// Per-project local UI view state for the Workspace screen (ADR 0078).
    pub project_workspace_views: BTreeMap<ProjectId, ProjectWorkspaceViewState>,
    /// Each run's shipping requests this device sent and has no answer
    /// to yet, and their last error (ADR 0082).
    pub ship: ShipFlows,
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
    inbox_history_loaded: bool,
    /// The new runs this interface asked for that the host has not
    /// started (issue #102).
    pub launches: Launches,
    /// The New Run request that may still take the composer to its reply.
    composer_launch_to_open: Option<String>,
    /// The issue each project's New run starts on, picked there (issue
    /// #103): a pick in one project never follows into another.
    new_run_issues: BTreeMap<ProjectId, String>,
    /// The first run asked for at the end of onboarding, held until the
    /// project being set up is there and cloned (issue #109).
    pub first_run: Option<FirstRun>,
}

/// The first run onboarding asks for: the task, its model, and the
/// project being set up it starts in (issue #109).
#[derive(Debug, Clone, PartialEq)]
pub struct FirstRun {
    pub prompt: String,
    pub model: crate::models::ModelChoice,
    /// Where the repositories went: the project the run starts in.
    pub into: AddTo,
    /// Ordered repositories from the setup that armed this task.
    repositories: Vec<String>,
    /// The exact destination if it was already listed on submission.
    project: Option<ProjectId>,
}

/// Why the first run waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstRunWait {
    /// The project is not listed yet.
    Project,
    /// This repository is still cloning.
    Cloning(String),
    /// This repository did not clone, for this reason.
    CloneFailed(String, String),
}

impl HeadlessWorkspace {
    /// A workspace on the inbox, with nothing from the host yet, whose
    /// Class A edits carry `replica`.
    pub fn new(replica: ReplicaId) -> Self {
        let mut workspace = Self {
            client_release: NoticeHistory::default(),
            client_release_host: None,
            client_graph: crate::client_graph_replica::Replica::default(),
            client_peer: None,
            synced: crate::client_navigation::WorkspaceReplica::default(),
            navigation: std::sync::Mutex::default(),
            views: BTreeMap::new(),
            flows: RunFlows::default(),
            hlc: HlcClock::new(replica),
            route: Route::inbox(),
            back_stack: Vec::new(),
            setup: Setup::default(),
            setup_finished: false,
            setup_goal: None,
            adding_to: AddTo::New(String::new()),
            project_add_clones: Vec::new(),
            project_clone_requests: None,
            pairing: Pairing::default(),
            run_ui: RunUiTable::default(),
            open_projects: HashSet::new(),
            project: None,
            switcher_open: false,
            project_workspace_views: BTreeMap::new(),
            ship: ShipFlows::default(),
            fields: WorkspaceFields::default(),
            composer_draft_shown: String::new(),
            composer_draft_key_loaded: None,
            merkle_session: None,
            confirmed_generation: 0,
            inbox_history_loaded: false,
            launches: Launches::default(),
            composer_launch_to_open: None,
            new_run_issues: BTreeMap::new(),
            first_run: None,
        };
        workspace.composer_draft_key_loaded = workspace.composer_draft_key();
        workspace
    }

    /// The Review & ship screen's state for `run` (ADR 0082).
    pub fn review_ship(&self, run: &RunId) -> ReviewShip {
        review_ship(
            self.synced.runs.iter().find(|view| &view.id == run),
            self.synced.pull_requests.get(run),
            self.ship.get(run),
        )
    }

    /// `repo`'s pull request title and description in `run`, as opening
    /// will send them: the person's edit, else the draft (issue #104).
    pub fn pull_request_text(
        &self,
        run: &RunId,
        repo: &str,
    ) -> Option<(String, String)> {
        let pr = self.synced.pull_requests.get(run)?;
        self.ship
            .text(run, pr, repo)
            .map(|(title, body)| (title.to_owned(), body.to_owned()))
    }

    /// Whether `run`'s draft can be edited now: while it can be opened.
    pub fn can_edit_pull_request(&self, run: &RunId) -> bool {
        self.review_ship(run).actions.contains(&ShipIntent::Open)
    }

    /// Edits `repo`'s pull request title and description in `run` before
    /// it opens (issue #104).
    pub fn edit_pull_request(
        &mut self,
        run: &RunId,
        repo: &str,
        title: String,
        body: String,
    ) {
        if !self.can_edit_pull_request(run) {
            return;
        }
        if let Some(pr) = self.synced.pull_requests.get(run) {
            self.ship.edit(run, pr, repo, title, body);
        }
    }

    /// Asks the host for `intent` on `run`, when its Review & ship
    /// screen offers it and no request is waiting for an answer.
    pub fn ship(
        &mut self,
        run: &RunId,
        intent: ShipIntent,
    ) -> Vec<WorkspaceEvent> {
        let view = self.review_ship(run);
        self.ship
            .request(run, intent, &view, self.synced.pull_requests.get(run))
            .into_iter()
            .collect()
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

    pub fn setup_finished(&self) -> bool {
        self.setup_finished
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
    pub fn persisted_replica(&self) -> PersistedReplica {
        let mut replica = PersistedReplica::new(
            self.hlc,
            self.synced.clone(),
            self.views.clone(),
        );
        replica.client_release = self.client_release.clone();
        replica.client_graph = self.client_graph.clone();
        replica
    }

    pub fn bind_client_graph_peer(
        &mut self,
        peer: Option<heiko_remote::outbox::ClientScope>,
    ) {
        self.client_graph.retain_peer(peer.as_ref());
        self.client_peer = peer;
    }

    /// The paired scope currently bound to the workspace replica.
    pub fn client_peer(&self) -> Option<&crate::pairing::ClientScope> {
        self.client_peer.as_ref()
    }

    /// Sets the authority for the selected graph independently of its catalog values.
    pub fn bind_client_graph_access(
        &mut self,
        access: Option<heiko_ui_client::graph::shared::Access>,
    ) {
        if let Some(peer) = &self.client_peer {
            self.client_graph.bind(peer, access);
            self.observe_shared_client_graph();
        }
    }

    pub fn client_graph_view(
        &self,
        epic: Option<&heiko_ui_client::RecordId>,
        offline: bool,
    ) -> crate::client_graph_replica::View<'_> {
        if self.client_peer.is_none() {
            return crate::client_graph_replica::View::Waiting;
        }
        self.client_graph.view(epic, offline)
    }

    /// Public Graph data for the exact project visible in this window.
    /// Phones use the independently authorized replica, including offline.
    pub fn client_graph_page(
        &self,
        project: &str,
        epic: Option<&heiko_ui_client::RecordId>,
        phone_online: Option<bool>,
    ) -> crate::client_graph_replica::Page {
        use crate::client_graph_replica::{Page, PageState};

        if self.active_project_id().as_ref().map(ProjectId::as_str)
            != Some(project)
        {
            return Page::new(project, epic, PageState::Denied);
        }
        if let Some(online) = phone_online {
            if let Some(scope) = self.client_graph.scope() {
                if self.client_peer.is_none() || scope.project != project {
                    return Page::new(project, epic, PageState::Denied);
                }
                return self.client_graph.page(
                    Page::new(project, epic, PageState::Loading),
                    !online,
                );
            }
            let state =
                if self.synced.catalog.shared_client_graph(project).is_some() {
                    PageState::Denied
                } else {
                    PageState::Missing
                };
            return Page::new(project, epic, state);
        }
        let page = Page::new(project, epic, PageState::Missing);
        match self.synced.catalog.shared_client_graph(project) {
            Some(published) => {
                page.observe(&published, Some(&published), false)
            }
            None => page,
        }
    }

    fn observe_shared_client_graph(&mut self) {
        let Some(access) = self.client_graph.scope() else {
            return;
        };
        match self.synced.catalog.shared_client_graph(&access.project) {
            Some(graph) if graph.access() == access => {
                self.client_graph.observe(graph);
            }
            Some(_) | None => {
                self.client_graph.remove();
            }
        }
    }

    pub fn client_release(&self) -> Option<&Notice> {
        self.client_release.latest()
    }

    pub fn client_release_history(&self) -> &NoticeHistory {
        &self.client_release
    }

    pub fn bind_client_release_host(&mut self, host: Option<ReplicaId>) {
        self.client_release_host = host;
        if let Some(host) = host {
            self.client_release.bind_host(&host.to_string());
        } else {
            self.client_release = NoticeHistory::default();
        }
    }

    pub fn observe_client_release(&mut self) {
        if let Ok(notice) = self.synced.catalog.client_release() {
            let _ = self.client_release.observe(notice);
        }
    }

    /// Restores a persisted offline phone replica (`replica.cbor`), replacing
    /// the workspace's HLC clock, synced state, and cached plugin views, then
    /// re-projecting projects and the collaborative composer draft.
    pub fn restore_replica(
        &mut self,
        replica: PersistedReplica,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let PersistedReplica {
            hlc,
            synced,
            views,
            mut client_release,
            mut client_graph,
            ..
        } = replica;
        client_graph.validate();
        if let Some(peer) = &self.client_peer {
            client_graph.retain_peer(Some(peer));
        }
        self.client_graph = client_graph;
        client_release.validate();
        if let Some(host) = self.client_release_host {
            client_release.bind_host(&host.to_string());
        }
        self.client_release = client_release;
        self.hlc = hlc;
        self.synced = crate::client_navigation::WorkspaceReplica::default();
        self.flows = RunFlows::default();
        self.views = views;
        self.run_ui = RunUiTable::default();
        self.open_projects.clear();
        self.project = None;
        self.project_workspace_views.clear();
        self.ship = ShipFlows::default();
        self.fields.composer.clear();
        self.composer_draft_shown.clear();
        self.composer_draft_key_loaded = None;
        self.merkle_session = None;
        self.confirmed_generation = 0;
        self.apply(&HostUpdate::Snapshot(Box::new(synced)), now)
            .events
    }

    /// Restores persisted Class A CRDT state and HLC clock (cold start without
    /// `replica.cbor`), replacing `hlc` and `synced.crdt`.
    pub fn restore_class_a(
        &mut self,
        class_a: PersistedClassA,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let PersistedClassA { state, hlc, .. } = class_a;
        self.hlc = hlc;
        self.synced.crdt = ClassAState::new();
        self.composer_draft_shown.clear();
        self.composer_draft_key_loaded = None;
        self.apply(&HostUpdate::ClassADelta(Box::new(state)), now)
            .events
    }

    /// Resets all host-bound replicated state (Class A CRDT, Class B synced
    /// state and cached plugin views, composer draft, and causal HLC clock)
    /// when forgetting or switching paired computers.
    pub fn reset_replica(&mut self) {
        self.client_release = NoticeHistory::default();
        self.bind_client_release_host(self.client_release_host);
        self.client_graph = Default::default();
        self.synced = crate::client_navigation::WorkspaceReplica::default();
        self.flows = RunFlows::default();
        self.hlc = HlcClock::new(ReplicaId::random());
        self.views.clear();
        self.run_ui = RunUiTable::default();
        self.open_projects.clear();
        self.project = None;
        self.project_workspace_views.clear();
        self.fields.composer.clear();
        self.composer_draft_shown.clear();
        self.composer_draft_key_loaded = None;
        self.merkle_session = None;
        self.inbox_history_loaded = false;
        self.confirmed_generation = 0;
        self.sync_composer_draft();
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
    /// state and the three Class B Merkle domains (`catalog`, `runs`, `views`).
    pub fn root_digest(&self) -> RootDigest {
        ClassBMerkle::from_synced(&self.synced, &self.views)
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
        let local_merkle = ClassBMerkle::from_synced(&self.synced, &self.views);
        let local_root =
            local_merkle.root_digest(&self.synced.crdt, &DotContext::new());
        let mut ups = Vec::new();
        if local_root.crdt_state != host_root.crdt_state {
            ups.push(PhoneUp::SyncClassA(Box::new(self.synced.crdt.clone())));
        }
        if local_root.catalog == host_root.catalog
            && local_root.runs == host_root.runs
            && local_root.views == host_root.views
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
        let Some(session) = &mut self.merkle_session else {
            return MerkleReplyApplied::default();
        };
        if session.generation != generation
            || session.target_root(domain) != target_root
        {
            return MerkleReplyApplied::default();
        }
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
        let Some(session) = &mut self.merkle_session else {
            return MerkleReplyApplied::default();
        };
        if session.generation != generation
            || session.target_root(domain) != target_root
        {
            return MerkleReplyApplied::default();
        }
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
        let Ok(rebuilt_views) = merkle.views_map() else {
            return (MerkleOutcome::Rejected, Vec::new());
        };
        self.views = rebuilt_views;
        let events = self
            .apply(&HostUpdate::Snapshot(Box::new(rebuilt_synced)), now)
            .events;
        self.confirmed_generation = session_generation;
        (MerkleOutcome::Published, events)
    }

    /// The replies of `run` the person has not seen: the run's pill.
    pub fn unread(&self, run: &RunView) -> usize {
        replies(run).saturating_sub(self.run_ui.seen(&run.id))
    }

    /// The replies of `run` recorded as seen on this device.
    pub fn seen_replies(&self, run: &RunId) -> usize {
        self.run_ui.seen(run)
    }

    /// The active project id for project-scoped surfaces (New Run drafts,
    /// Workspace, etc.): the explicitly selected project if listed (or before
    /// the catalog loads), else the first listed project, else the first
    /// known project workspace.
    pub fn active_project_id(&self) -> Option<ProjectId> {
        self.project
            .clone()
            .filter(|id| {
                !id.0.is_empty()
                    && (self.synced.catalog.projects.is_empty()
                        || self.synced.catalog.is_listed_project(id))
            })
            .or_else(|| {
                self.synced
                    .catalog
                    .listed_projects()
                    .next()
                    .map(|project| project.id.clone())
            })
            .or_else(|| self.synced.project_workspaces.keys().next().cloned())
    }

    /// Whether `run` belongs to the currently active project (or any project
    /// when no project is configured yet).
    pub fn run_in_active_project(&self, run: &RunView) -> bool {
        let Some(active) = self.active_project_id() else {
            return true;
        };
        self.project_of(run) == active
    }

    /// Whether `run` currently appears in the active project's Waiting inbox.
    pub fn run_in_inbox(&self, run: &RunView) -> bool {
        if self.synced.closed.contains(&run.id) {
            return false;
        }
        if !self.run_in_active_project(run) {
            return false;
        }
        run_attention(run).needs_you() || self.unread(run) > 0
    }

    /// Whether `run` appears in the active project's Done inbox tab (resolved
    /// and no longer waiting on you).
    pub fn run_in_inbox_done(&self, run: &RunView) -> bool {
        if !self.run_in_active_project(run) || self.run_in_inbox(run) {
            return false;
        }
        !run.status.is_live() || run.ending.is_some()
    }

    /// Empty tabs are authoritative after history or a coherent replica arrived.
    pub fn inbox_history_available(&self) -> bool {
        self.inbox_history_loaded || self.confirmed_generation > 0
    }

    /// Resolves the run currently previewed by [`Route::Inbox`], if any.
    ///
    /// Matches an explicit `item` id (`"inbox-<run_id>"` or `"<run_id>"`)
    /// against waiting inbox runs. The first waiting run is implicit only
    /// before an item has been selected.
    pub fn inbox_preview_run(&self) -> Option<RunId> {
        let Route::Inbox { done, item } = &self.route else {
            return None;
        };
        if *done {
            return None;
        }
        if let Some(selected) = item {
            let target = selected.strip_prefix("inbox-").unwrap_or(selected);
            return self
                .synced
                .runs
                .iter()
                .find(|r| r.id.0.as_ref() == target && self.run_in_inbox(r))
                .map(|run| run.id.clone());
        }
        self.synced
            .runs
            .iter()
            .find(|r| self.run_in_inbox(r))
            .map(|r| r.id.clone())
    }

    /// The existing run targeted by the active composer (`Route::Run` or the
    /// previewed run on `Route::Inbox`), if any.
    pub fn composer_target_run(&self) -> Option<RunId> {
        match &self.route {
            Route::Run(run) => Some(run.clone()),
            Route::Inbox { .. } => self.inbox_preview_run(),
            _ => None,
        }
    }

    fn run(&self, id: &RunId) -> Option<&RunView> {
        self.synced.runs.iter().find(|run| &run.id == id)
    }

    // What the host says.

    /// Applies what the host sent, at `now` on this device's clock.
    pub fn apply(&mut self, update: &HostUpdate, now: u64) -> Applied {
        if let Some(session) = &mut self.merkle_session
            && !matches!(
                update,
                HostUpdate::ClassADelta(_)
                    | HostUpdate::RootHeartbeat { .. }
                    | HostUpdate::MerkleReply { .. }
                    | HostUpdate::MerklePut { .. }
                    | HostUpdate::Alert { .. }
                    | HostUpdate::RepositoryFinished { .. }
                    | HostUpdate::Picture { .. }
                    | HostUpdate::Pictures { .. }
                    | HostUpdate::PluginReply { .. }
                    | HostUpdate::Called { .. }
                    | HostUpdate::PluginFetched { .. }
                    | HostUpdate::ProjectWorkspaceFileDiff { .. }
            )
        {
            session.live_stream_mutated = true;
        }
        let known_runs = self.synced.runs.len();
        let sample_query = self.synced.catalog.store.sample_query.clone();
        let out = self.synced.updating(update).apply_update(
            &mut self.flows,
            &mut self.hlc,
            now,
            update,
        );
        let mut events: Vec<WorkspaceEvent> =
            out.close_run.into_iter().collect();
        self.ship.observe(update);
        match update {
            HostUpdate::Setup(SetupUpdate::CloneForProject {
                project,
                clone,
                request,
            }) => {
                let expected = self.project_clone_request(&clone.name);
                let request_matches = if self.scoped_project_clones() {
                    expected.is_some() && expected == *request
                } else {
                    request.is_none()
                };
                let ready_in_project = !self.scoped_project_clones()
                    || clone.state != CloneState::Ready
                    || clone.id.as_ref().is_some_and(|id| {
                        self.synced.catalog.repo_by_id(id).is_some_and(|repo| {
                            !repo.hidden && repo.project == *project
                        })
                    });
                if self.route == Route::Setup(SetupStep::Repos)
                    && self.adding_to == AddTo::Project(project.clone())
                    && self.synced.catalog.is_listed_project(project)
                    && request_matches
                    && ready_in_project
                    && let Some(active) =
                        self.project_add_clones.iter_mut().find(|entry| {
                            entry.name == clone.name
                                && matches!(
                                    entry.state,
                                    CloneState::Cloning { .. }
                                )
                        })
                {
                    *active = clone.clone();
                    if self
                        .project_add_clones
                        .iter()
                        .all(|entry| entry.state == CloneState::Ready)
                    {
                        events.extend(self.leave_setup());
                    }
                }
            }
            HostUpdate::Setup(setup) => self.setup.update(setup.clone()),
            HostUpdate::Catalog(_) => {
                self.observe_client_release();
                self.observe_shared_client_graph();
                // The query box starts from the store's sample, until
                // typed in.
                let typed = self.fields.query.text();
                if typed.trim().is_empty() || typed == sample_query {
                    let sample = self.synced.catalog.store.sample_query.clone();
                    self.fields.query.set_text(sample);
                }
                self.restore_projects();
            }
            HostUpdate::History(_) => {
                self.inbox_history_loaded = true;
                // What happened while heiko was closed is not news.
                for run in self.synced.runs.iter().skip(known_runs) {
                    self.run_ui.set_seen(&run.id, replies(run));
                }
            }
            HostUpdate::Snapshot(_) => {
                self.inbox_history_loaded = true;
                self.observe_client_release();
                self.observe_shared_client_graph();
                self.restore_projects();
                for (project, snapshot) in &self.synced.project_workspaces {
                    events.extend(
                        self.project_workspace_views
                            .entry(project.clone())
                            .or_default()
                            .on_snapshot(snapshot),
                    );
                }
                self.sync_composer_draft();
            }
            HostUpdate::ClassADelta(_) => {
                if !self.synced.catalog.projects.is_empty() {
                    self.project_workspace_views.retain(|id, _| {
                        self.synced.catalog.is_listed_project(id)
                    });
                }
                self.sync_composer_draft();
            }
            HostUpdate::ProjectWorkspace(snapshot) => {
                if let Some(current) =
                    self.synced.project_workspaces.get(&snapshot.project)
                {
                    events.extend(
                        self.project_workspace_views
                            .entry(snapshot.project.clone())
                            .or_default()
                            .on_snapshot(current),
                    );
                }
            }
            HostUpdate::ProjectWorkspaceFileDiff {
                project,
                repo,
                path,
                diff_key,
                diff,
                error,
            } => {
                let current = self.synced.project_workspaces.get(project);
                self.project_workspace_views
                    .entry(project.clone())
                    .or_default()
                    .on_file_diff(
                        current,
                        repo.clone(),
                        path.clone(),
                        diff_key.clone(),
                        diff.clone(),
                        error.clone(),
                    );
            }
            HostUpdate::Run(view) => {
                if let Some(req) = view.fork_request.as_deref()
                    && let Some(launch) = self.launches.started(req)
                    && self.opens_launched(&launch)
                {
                    events.extend(self.navigate(Route::Run(view.id.clone())));
                } else if let Some(req) = view.fork_request.as_deref() {
                    for view_state in self.project_workspace_views.values_mut()
                    {
                        if view_state.on_extracted_run(
                            &view.id,
                            &view.title,
                            Some(req),
                        ) {
                            break;
                        }
                    }
                }
            }
            HostUpdate::LaunchFailed { request, error } => {
                self.launches.failed(request, error.clone());
            }
            HostUpdate::ProjectWorkspaceRejected {
                project,
                operation,
                request,
                error,
            } => {
                if let Some(view) =
                    self.project_workspace_views.get_mut(project)
                {
                    use crate::project_workspace::WorkspaceOperation;
                    match operation {
                        WorkspaceOperation::Move => {
                            view.on_move_failed(Some(request), error.clone());
                        }
                        WorkspaceOperation::Extract => {
                            view.on_extract_failed(
                                Some(request),
                                error.clone(),
                            );
                        }
                    }
                }
            }
            HostUpdate::Views { answers } => {
                for (key, built) in answers {
                    self.views.insert(key.clone(), built.clone());
                }
            }
            _ => {}
        }
        if out.runs_shape_changed {
            events.extend(self.settle_replaced_runs());
        }
        if matches!(
            update,
            HostUpdate::Catalog(_)
                | HostUpdate::Setup(_)
                | HostUpdate::Repo { .. }
                | HostUpdate::Snapshot(_)
                | HostUpdate::ClassADelta(_)
        ) {
            events.extend(self.dispatch_first_run(now));
        }
        self.mark_open_seen();
        self.sync_composer_draft();
        Applied {
            mirror_updates: out.mirror_updates,
            events,
        }
    }

    /// Asks the host for a new run in the active project, and clears
    /// the composer's draft, which the launch now holds (issue #102).
    /// The run opens when the host starts it, if the person is still on
    /// this project's New run screen then.
    /// It starts on the issue picked on this project's New run, which
    /// the launch takes.
    pub fn launch_new_run(
        &mut self,
        prompt: String,
        images: Vec<heiko_ai::message::ImageContent>,
        model: crate::models::ModelChoice,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let project = self.active_project_id().unwrap_or_default();
        let issue = self.new_run_issues.remove(&project);
        self.launch_into(project, prompt, images, model, issue, now)
    }

    /// The launch from the active project's issue detail, if awaiting an answer
    /// or available to retry. Composer launches have their own intent.
    pub fn issue_launch(&self, issue: &str) -> Option<&Launch> {
        let project = self.active_project_id().unwrap_or_default();
        self.launches.all().iter().find(|launch| {
            launch.project == project
                && launch.from_issue_detail
                && launch.issue.as_deref() == Some(issue)
        })
    }

    /// Starts a run from issue detail without consuming any composer draft.
    /// A repeated press waits on the original request or retries its failure.
    pub fn launch_issue(
        &mut self,
        issue: String,
        prompt: String,
        model: crate::models::ModelChoice,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        if let Some(launch) = self.issue_launch(&issue) {
            let request = launch.request.clone();
            return self.retry_launch(&request);
        }
        let ask = LaunchAsk {
            project: self.active_project_id().unwrap_or_default(),
            prompt,
            images: Vec::new(),
            model,
            issue: Some(issue),
            from_issue_detail: true,
        };
        vec![self.launches.submit(self.hlc.replica(), now, ask)]
    }

    /// The issue the active project's New run starts on, if one is
    /// picked there (issue #103).
    pub fn new_run_issue(&self) -> Option<&str> {
        let project = self.active_project_id().unwrap_or_default();
        self.new_run_issues.get(&project).map(String::as_str)
    }

    /// Picks the issue the active project's New run starts on, or none.
    pub fn select_new_run_issue(&mut self, issue: Option<String>) {
        if self.new_run_issue() != issue.as_deref() {
            self.keep_composing();
        }
        let project = self.active_project_id().unwrap_or_default();
        match issue {
            Some(issue) => {
                self.new_run_issues.insert(project, issue);
            }
            None => {
                self.new_run_issues.remove(&project);
            }
        }
    }

    /// [`Self::launch_new_run`] into `project`, whichever is active.
    fn launch_into(
        &mut self,
        project: ProjectId,
        prompt: String,
        images: Vec<heiko_ai::message::ImageContent>,
        model: crate::models::ModelChoice,
        issue: Option<String>,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let mut events: Vec<WorkspaceEvent> =
            self.clear_composer_draft(now).into_iter().collect();
        let ask = LaunchAsk {
            project,
            prompt,
            images,
            model,
            issue,
            from_issue_detail: false,
        };
        events.push(self.submit_composer_launch(now, ask));
        events
    }

    /// Edits the first task. A changed field needs a new explicit Start.
    pub fn edit_first_task(&mut self, text: String) {
        if self.fields.first_task.text() != text {
            self.fields.first_task.set_text(text);
            self.first_run = None;
        }
    }

    /// Asks for the first run of onboarding, on `prompt` (issue #109): in
    /// the project being set up, never another. It starts as soon as
    /// that project is listed and its repositories cloned; until then
    /// the task waits, kept, and [`Self::first_run_wait`] says why.
    pub fn start_first_run(
        &mut self,
        prompt: String,
        model: crate::models::ModelChoice,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        if prompt.trim().is_empty() {
            return Vec::new();
        }
        self.fields.first_task.set_text(prompt.clone());
        let into = self.adding_into().unwrap_or_else(|| self.adding_to.clone());
        let repositories = self
            .setup
            .clones
            .iter()
            .map(|clone| clone.name.clone())
            .collect();
        let project = match &into {
            AddTo::Project(project) => Some(project.clone()),
            AddTo::New(name) => self.first_run_named_project(name),
            AddTo::Own => None,
        };
        self.first_run = Some(FirstRun {
            prompt,
            model,
            into,
            repositories,
            project,
        });
        self.dispatch_first_run(now)
    }

    fn first_run_named_project(&self, name: &str) -> Option<ProjectId> {
        let mut matching = self
            .synced
            .catalog
            .listed_projects()
            .filter(|project| project.name == name);
        let project = matching.next()?;
        matching.next().is_none().then(|| project.id.clone())
    }

    /// The exact project the first task was queued for.
    pub fn first_run_project(&self) -> Option<ProjectId> {
        let first = self.first_run.as_ref()?;
        let catalog = &self.synced.catalog;
        let clone_project = |name: &str| {
            let clone =
                self.setup.clones.iter().find(|clone| clone.name == name)?;
            let repo = catalog.repo_by_id(clone.id.as_ref()?)?;
            if repo.hidden
                || repo.forge.as_deref().is_some_and(|forge| forge != name)
            {
                return None;
            }
            catalog
                .is_listed_project(&repo.project)
                .then_some(&repo.project)
        };
        let project = match (&first.into, &first.project) {
            (_, Some(project)) => project.clone(),
            (AddTo::New(name), None) => self.first_run_named_project(name)?,
            (AddTo::Own, None) => {
                clone_project(first.repositories.first()?)?.clone()
            }
            (AddTo::Project(_), None) => return None,
        };
        if !catalog.is_listed_project(&project) {
            return None;
        }
        if !matches!(first.into, AddTo::Own)
            && first
                .repositories
                .iter()
                .any(|name| clone_project(name) != Some(&project))
        {
            return None;
        }
        Some(project)
    }

    /// Why the first run has not started: `None` when it is not waiting.
    pub fn first_run_wait(&self) -> Option<FirstRunWait> {
        let first = self.first_run.as_ref()?;
        for name in &first.repositories {
            let state = self
                .setup
                .clones
                .iter()
                .find(|clone| &clone.name == name)
                .map(|clone| &clone.state);
            match state {
                Some(CloneState::Failed(why)) => {
                    return Some(FirstRunWait::CloneFailed(
                        name.clone(),
                        why.clone(),
                    ));
                }
                Some(CloneState::Cloning { .. }) | None => {
                    return Some(FirstRunWait::Cloning(name.clone()));
                }
                Some(CloneState::Ready) => {}
            }
        }
        self.first_run_project()
            .is_none()
            .then_some(FirstRunWait::Project)
    }

    /// Starts the waiting first run once nothing holds it: leaves
    /// onboarding for the New run screen of its project, where the run
    /// opens once the host starts it.
    fn dispatch_first_run(&mut self, now: u64) -> Vec<WorkspaceEvent> {
        if self
            .first_run
            .as_ref()
            .is_some_and(|first| first.prompt != self.fields.first_task.text())
        {
            self.first_run = None;
        }
        if self.first_run.is_none() || self.first_run_wait().is_some() {
            return Vec::new();
        }
        let Some(project) = self.first_run_project() else {
            return Vec::new();
        };
        let Some(first) = self.first_run.take() else {
            return Vec::new();
        };
        self.fields.first_task.clear();
        let mut events = self.finish_setup();
        self.project = Some(project.clone());
        events.extend(self.navigate(Route::NewRun));
        let ask = LaunchAsk {
            project,
            prompt: first.prompt.trim().to_owned(),
            images: Vec::new(),
            model: first.model,
            issue: None,
            from_issue_detail: false,
        };
        events.push(self.submit_composer_launch(now, ask));
        events
    }

    fn submit_composer_launch(
        &mut self,
        now: u64,
        ask: LaunchAsk,
    ) -> WorkspaceEvent {
        let event = self.launches.submit(self.hlc.replica(), now, ask);
        if let WorkspaceEvent::NewRun { request, .. } = &event {
            self.composer_launch_to_open.clone_from(request);
        }
        event
    }

    /// Keeps a pending run from taking over a composer the user has reused.
    pub fn keep_composing(&mut self) {
        self.composer_launch_to_open = None;
    }

    /// Sends the failed launch `request` again, as it was (issue #101).
    pub fn retry_launch(&mut self, request: &str) -> Vec<WorkspaceEvent> {
        let Some(event) = self.launches.retry(request) else {
            return Vec::new();
        };
        if self.route == Route::NewRun
            && self.fields.composer.text().is_empty()
            && self.new_run_issue().is_none()
            && self.launches.get(request).is_some_and(|launch| {
                !launch.from_issue_detail
                    && self.active_project_id().as_ref()
                        == Some(&launch.project)
            })
        {
            self.composer_launch_to_open = Some(request.to_owned());
        }
        vec![event]
    }

    /// Takes the failed launch `request` back into the composer, at
    /// `now`, to edit (issue #101): its prompt goes after whatever the
    /// composer holds now, so a newer draft is never written over. The
    /// launch is answered: its issue is picked again unless another is
    /// picked now; its images are the caller's to put back.
    pub fn edit_launch(
        &mut self,
        request: &str,
        now: u64,
    ) -> Option<(Launch, Option<WorkspaceEvent>)> {
        // Only into the composer of the launch's own New run screen.
        let project = &self.launches.get(request)?.project;
        if !matches!(self.route, Route::NewRun)
            || &self.active_project_id().unwrap_or_default() != project
        {
            return None;
        }
        let launch = self.launches.take_failed(request)?;
        let current = self.fields.composer.text().trim_end().to_owned();
        let text = if current.is_empty() {
            launch.prompt.clone()
        } else if launch.prompt.is_empty() {
            current
        } else {
            format!("{current}\n\n{}", launch.prompt)
        };
        self.fields.composer.set_text(text);
        let event = self.composer_changed(now);
        if let Some(issue) = &launch.issue {
            self.new_run_issues
                .entry(launch.project.clone())
                .or_insert_with(|| issue.clone());
        }
        Some((launch, event))
    }

    /// Drops the failed launch `request`.
    pub fn dismiss_launch(&mut self, request: &str) -> Option<Launch> {
        self.launches.take_failed(request)
    }

    /// Opens a correlated run only from the launch's original screen and project.
    fn opens_launched(&self, launch: &Launch) -> bool {
        let same_screen = match &self.route {
            Route::NewRun => {
                !launch.from_issue_detail
                    && self.composer_launch_to_open.as_deref()
                        == Some(&launch.request)
                    && self.fields.composer.text().is_empty()
            }
            Route::Issue { issue } => {
                launch.from_issue_detail && launch.issue.as_ref() == Some(issue)
            }
            _ => false,
        };
        same_screen
            && self.active_project_id().unwrap_or_default() == launch.project
    }

    /// Applies a run's event streamed on the computer that runs it.
    pub fn apply_streamed(
        &mut self,
        event: &RunEvent,
        now: u64,
    ) -> AppliedEvent {
        let out = self.synced.streaming(event).apply_event(
            &mut self.flows,
            &mut self.hlc,
            now,
            event,
        );
        self.mark_open_seen();
        out
    }

    /// Forgets the presentation of runs that are gone, and leaves a
    /// screen about one for the inbox.
    fn settle_replaced_runs(&mut self) -> Vec<WorkspaceEvent> {
        let live: HashSet<&RunId> =
            self.synced.runs.iter().map(|run| &run.id).collect();
        self.run_ui.retain_live(&live);
        if self.route.run().is_some_and(|id| self.run(id).is_none()) {
            self.back_stack.clear();
            self.route = Route::inbox();
            return self.entered();
        }
        Vec::new()
    }

    // Navigation.

    /// Opens a screen, remembering the current one for [`Self::go_back`];
    /// the screen on show already is no change.
    /// Records a steered user message on an open run.
    pub fn steer(&mut self, run: RunId, text: String) -> bool {
        let open = self
            .synced
            .runs
            .iter()
            .any(|r| r.id == run && !self.synced.closed.contains(&r.id));
        if open {
            self.flows.steer(run, text);
        }
        open
    }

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
        if route == self.route {
            return Vec::new();
        }
        let issues_project = if matches!(self.route, Route::Issues { .. })
            || self.route.issues_graph().is_some()
        {
            self.active_project_id()
        } else {
            None
        };
        let previous = std::mem::replace(&mut self.route, route);
        self.back_stack.push(NavigationEntry {
            route: previous,
            issues_project,
        });
        if self.back_stack.len() > BACK_STACK_DEPTH {
            self.back_stack.remove(0);
        }
        self.entered()
    }

    fn pop_route(&mut self) -> Route {
        self.back_stack
            .pop()
            .map_or_else(Route::inbox, |entry| entry.route)
    }

    /// Returns to the previous screen, or to the inbox.
    pub fn go_back(&mut self) -> Vec<WorkspaceEvent> {
        self.route = self.pop_route();
        self.entered()
    }

    /// Returns from issue detail to the originating Board, List or Graph. A direct
    /// link uses the default Board and replaces the detail in history.
    pub fn return_to_issues(&mut self) -> Vec<WorkspaceEvent> {
        while self
            .back_stack
            .last()
            .is_some_and(|entry| matches!(entry.route, Route::Issue { .. }))
        {
            self.back_stack.pop();
        }
        let project = self.active_project_id();
        let origin = self
            .back_stack
            .pop_if(|entry| {
                matches!(entry.route, Route::Issues { .. })
                    || entry.route.issues_graph().is_some()
            })
            .filter(|entry| entry.issues_project == project);
        self.route = origin.map_or_else(
            || Route::Issues {
                view: crate::route::IssuesView::Board,
                column: None,
                filters: Default::default(),
            },
            |entry| entry.route,
        );
        self.entered()
    }

    /// A phone tab starts its own history.
    pub fn switch_tab(&mut self, tab: Tab) -> Vec<WorkspaceEvent> {
        self.back_stack.clear();
        self.route = tab.route();
        self.entered()
    }

    /// What arriving on the route changes: the screen's project is
    /// selected and open, an onboarding goal and a pairing under way end
    /// off their screens, the run on show is seen, and the composer
    /// holds the screen's draft.
    fn entered(&mut self) -> Vec<WorkspaceEvent> {
        let mut events = Vec::new();
        if let Some(project) = self
            .screen_project()
            .filter(|id| self.synced.catalog.is_listed_project(id))
        {
            if self.open_projects.insert(project.clone()) {
                events.push(self.open_projects_event());
            }
            self.project = Some(project);
        }
        if matches!(self.route, Route::Workspace)
            && let Some(project) = self
                .project
                .clone()
                .filter(|id| {
                    self.synced.catalog.projects.is_empty()
                        || self.synced.catalog.is_listed_project(id)
                })
                .or_else(|| {
                    self.synced
                        .catalog
                        .listed_projects()
                        .next()
                        .map(|project| project.id.clone())
                })
        {
            events.push(WorkspaceEvent::RefreshProjectWorkspace { project });
        }
        if !matches!(self.route, Route::Setup(_)) {
            self.setup_goal = None;
            self.project_add_clones.clear();
            self.project_clone_requests = None;
        } else if self.route == Route::Setup(SetupStep::Repos)
            && self.setup_goal == Some(SetupGoal::Repos)
            && matches!(self.adding_to, AddTo::Project(_))
        {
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
        if let Route::Run(id) = &self.route
            && let Some(run) = self.synced.runs.iter().find(|run| &run.id == id)
        {
            self.run_ui.set_seen(&run.id, replies(run));
        }
    }

    // Projects.

    /// The project `run` belongs to: the one its home repository is in,
    /// else the one it recorded, or the first listed when the host did
    /// not say.
    pub fn project_of(&self, run: &RunView) -> ProjectId {
        let catalog = &self.synced.catalog;
        if let Some(home) =
            run.repos.first().and_then(|id| catalog.repo_by_id(id))
        {
            return home.project.clone();
        }
        if run.project.0.is_empty()
            && let Some(first) = catalog.listed_projects().next()
        {
            return first.id.clone();
        }
        run.project.clone()
    }

    /// The project the screen is about: a plugin's page of one, or the
    /// project of the run it shows.
    fn screen_project(&self) -> Option<ProjectId> {
        match self.route.project() {
            Some(id) => Some(ProjectId::from(id)),
            None => self
                .route
                .run()
                .and_then(|id| self.run(id))
                .map(|run| self.project_of(run)),
        }
    }

    /// Opens the projects the host had open, or the selected one, and
    /// forgets any no longer listed.
    fn restore_projects(&mut self) {
        let catalog = &self.synced.catalog;
        self.open_projects
            .retain(|id| catalog.is_listed_project(id));
        if !catalog.projects.is_empty() {
            self.project_workspace_views
                .retain(|id, _| catalog.is_listed_project(id));
        }
        if self.open_projects.is_empty() {
            self.open_projects.extend(
                catalog
                    .open_projects
                    .iter()
                    .filter(|id| catalog.is_listed_project(id))
                    .cloned(),
            );
        }
        if self
            .project
            .as_ref()
            .is_none_or(|id| !self.synced.catalog.is_listed_project(id))
        {
            self.project = self
                .screen_project()
                .filter(|id| self.synced.catalog.is_listed_project(id))
                .or_else(|| {
                    self.synced
                        .catalog
                        .listed_projects()
                        .next()
                        .map(|project| project.id.clone())
                });
        }
        if self.open_projects.is_empty() {
            self.open_projects.extend(self.project.clone());
        }
    }

    /// The open projects, in the switcher's order, for the host to open
    /// the same way next time.
    fn open_projects_event(&self) -> WorkspaceEvent {
        WorkspaceEvent::OpenProjects(
            self.synced
                .catalog
                .listed_projects()
                .filter(|project| self.open_projects.contains(&project.id))
                .map(|project| project.id.clone())
                .collect(),
        )
    }

    /// Active work (ADR 0080): every open run of every listed project,
    /// by lane, the same whichever project is open.
    pub fn active_work(&self) -> crate::active::ActiveWork {
        crate::active::ActiveWork::of(
            &self.synced,
            |run| self.unread(run),
            |run| self.project_of(run),
        )
    }

    /// Opens `run` from Active work: its project becomes the open one,
    /// and the run's page opens, so its sidebar is the run's project's.
    pub fn open_active(&mut self, run: &RunId) -> Vec<WorkspaceEvent> {
        let Some(project) = self.run(run).map(|view| self.project_of(view))
        else {
            return Vec::new();
        };
        self.project = Some(project.clone());
        self.switcher_open = false;
        let mut events = Vec::new();
        if self.open_projects.insert(project) {
            events.push(self.open_projects_event());
        }
        events.extend(self.navigate(Route::Run(run.clone())));
        events
    }

    /// Closes `run`: it leaves the sidebar and Active work (History keeps
    /// it), and stops if it is going. The event carries the close's
    /// Class A delta, so every device closes it.
    pub fn close_run(&mut self, run: &RunId, now: u64) -> WorkspaceEvent {
        let stamp = self.hlc.tick(now);
        let delta =
            self.synced
                .crdt
                .set_closed(run, true, self.hlc.replica(), stamp);
        let synced = &mut *self.synced;
        synced.crdt.project_closed(&mut synced.closed);
        WorkspaceEvent::CloseRun {
            run: run.clone(),
            class_a: Some(ClassAStamp::new(stamp, Some(delta))),
        }
    }

    /// Selects the project and opens it; a screen of another project
    /// leaves for the inbox, and an in-progress inbox preview is cleared so
    /// the composer never silently targets another project's run.
    pub fn select_project(&mut self, id: &ProjectId) -> Vec<WorkspaceEvent> {
        self.project = Some(id.clone());
        self.switcher_open = false;
        let mut events = Vec::new();
        if self.open_projects.insert(id.clone()) {
            events.push(self.open_projects_event());
        }
        if self.screen_project().as_ref() != Some(id) {
            if matches!(self.route, Route::Inbox { .. }) {
                self.route = Route::inbox();
                events.extend(self.entered());
            } else {
                events.extend(self.navigate(Route::inbox()));
            }
        } else {
            self.sync_composer_draft();
        }
        events
    }

    /// Opens or closes a project in the phone's list, and selects it.
    pub fn toggle_project_open(&mut self, id: &ProjectId) -> WorkspaceEvent {
        if !self.open_projects.remove(id) {
            self.open_projects.insert(id.clone());
        }
        self.project = Some(id.clone());
        self.sync_composer_draft();
        self.open_projects_event()
    }

    /// Opens or closes the switcher's menu.
    pub fn toggle_switcher(&mut self) {
        self.switcher_open = !self.switcher_open;
    }

    // Project workspace (ADR 0078).

    /// Replicated workspace snapshot for `project`, if loaded.
    pub fn project_workspace(
        &self,
        project: &ProjectId,
    ) -> Option<&ProjectWorkspaceSnapshot> {
        self.synced.project_workspaces.get(project)
    }

    /// Device-local view state for `project`'s Workspace screen, if initialized.
    pub fn project_workspace_view(
        &self,
        project: &ProjectId,
    ) -> Option<&ProjectWorkspaceViewState> {
        self.project_workspace_views.get(project)
    }

    /// Pure derived view model for `project`'s Workspace screen.
    pub fn project_workspace_view_model(
        &self,
        project: &ProjectId,
    ) -> ProjectWorkspaceViewModel {
        let snapshot = self.synced.project_workspaces.get(project);
        match self.project_workspace_views.get(project) {
            Some(view) => view.view_model(snapshot),
            None => ProjectWorkspaceViewState::default().view_model(snapshot),
        }
    }

    /// Dispatches one [`ProjectWorkspaceIntent`] against `project`'s Workspace
    /// screen state and returns any resulting [`WorkspaceEvent`]s.
    pub fn project_workspace_intent(
        &mut self,
        project: ProjectId,
        intent: ProjectWorkspaceIntent,
    ) -> Vec<WorkspaceEvent> {
        let intent = match intent {
            ProjectWorkspaceIntent::ClickStartNewRun {
                model,
                request: None,
            } => ProjectWorkspaceIntent::ClickStartNewRun {
                model,
                request: Some(uuid::Uuid::new_v4().to_string()),
            },
            intent => intent,
        };
        let snapshot = self.synced.project_workspaces.get(&project);
        let view = self.project_workspace_views.entry(project).or_default();
        let mut events = view.reduce(snapshot, intent);
        for event in &mut events {
            if let WorkspaceEvent::MoveWorkspaceToRun { request, .. } = event
                && let Some(pending) = view.pending_move.as_mut()
            {
                let id = uuid::Uuid::new_v4().to_string();
                pending.request = Some(id.clone());
                *request = Some(id);
            }
        }
        events
    }

    // Onboarding.

    /// Opens onboarding at `step`, with no way back until it is done.
    pub fn start_setup(&mut self, step: SetupStep) -> Vec<WorkspaceEvent> {
        self.back_stack.clear();
        self.fields.project_name.clear();
        self.adding_to = AddTo::New(String::new());
        self.route = Route::Setup(step);
        self.entered()
    }

    /// Leaves the welcome for setup's first step.
    pub fn start_setup_steps(
        &mut self,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        let signed_in = self.synced.catalog.models.access.signed_in;
        self.advance_setup(SetupStep::Welcome, plugin_steps, false, signed_in)
    }

    /// The step bar's stages around `plugin_steps`.
    pub fn setup_stages(&self, plugin_steps: &[PluginSetupStep]) -> Vec<Stage> {
        Stage::all(
            plugin_steps
                .iter()
                .map(|plugin| (plugin.step, plugin.title.clone(), plugin.at)),
        )
    }

    /// Whether the repositories' step has something to pick:
    /// repositories listed, a forge signed in to list them, or the
    /// person asked for it.
    fn repos_to_pick(&self) -> bool {
        !self.setup.repos.is_empty()
            || self.synced.catalog.pull_requests
            || self.setup_goal == Some(SetupGoal::Repos)
    }

    /// Goes on from `from` to the next of setup's steps: the model's
    /// sign-in, the steps before the repositories (the forge's sign-in),
    /// the repositories when there are some to pick, the steps after
    /// them, then the end. Disabled steps are skipped. Past the welcome,
    /// once a provider signed in (`skip_remaining_models`, `signed_in`,
    /// or the catalog says so) the other model steps are skipped too. A
    /// step that is gone goes on from after the repositories.
    pub fn advance_setup(
        &mut self,
        from: SetupStep,
        plugin_steps: &[PluginSetupStep],
        skip_remaining_models: bool,
        signed_in: bool,
    ) -> Vec<WorkspaceEvent> {
        let found = |step: SetupStep| {
            plugin_steps.iter().find(|plugin| plugin.step == step)
        };
        let is_model = |step| {
            found(step).is_some_and(|plugin| plugin.at == SetupAt::Model)
        };
        let is_disabled =
            |step| found(step).is_some_and(|plugin| plugin.disabled);
        let sequence: Vec<SetupStep> = self
            .setup_stages(plugin_steps)
            .into_iter()
            .flat_map(|stage| stage.steps)
            .filter(|step| *step != SetupStep::Ready)
            .collect();
        let after_repos = sequence
            .iter()
            .position(|step| *step == SetupStep::Repos)
            .map_or(0, |n| n + 1);
        let start = match from {
            SetupStep::Welcome => 0,
            _ => sequence
                .iter()
                .position(|step| *step == from)
                .map_or(after_repos, |n| n + 1),
        };
        let repos_to_pick = self.repos_to_pick();
        let skip_models = skip_remaining_models
            || signed_in
            || self.synced.catalog.models.access.signed_in;
        let next = sequence.into_iter().skip(start).find(|step| {
            !is_disabled(*step)
                && (*step != SetupStep::Repos || repos_to_pick)
                && !(skip_models
                    && from != SetupStep::Welcome
                    && is_model(*step))
        });
        match next {
            Some(step) => self.navigate(Route::Setup(step)),
            None => self.end_setup_steps(),
        }
    }

    /// Past the last step: the host hears setup is done, once, and the
    /// clones and the first run's prompt show, or with nothing cloned, a
    /// new run.
    fn end_setup_steps(&mut self) -> Vec<WorkspaceEvent> {
        let mut events = Vec::new();
        if !self.setup_finished {
            self.setup_finished = true;
            events.push(WorkspaceEvent::SetupFinished {
                repos: self.setup.picked(),
            });
        }
        if self.setup.clones.is_empty() {
            events.extend(self.finish_setup());
        } else {
            events.extend(self.navigate(Route::Setup(SetupStep::Ready)));
        }
        events
    }

    /// The plugin on screen reports its step done: on to the next stage,
    /// skipping the other providers' steps once a provider's is done.
    pub fn plugin_setup_step_done(
        &mut self,
        plugin: &str,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        let Some(step) = self.plugin_step_on_screen(plugin) else {
            return Vec::new();
        };
        let is_model = plugin_steps
            .iter()
            .any(|found| found.step == step && found.at == SetupAt::Model);
        let signed_in = self.synced.catalog.models.access.signed_in;
        self.advance_setup(step, plugin_steps, is_model, signed_in)
    }

    /// The person skips the plugin's step on screen: another provider
    /// is offered while none is signed in, else the next stage.
    pub fn skip_plugin_setup_step(
        &mut self,
        plugin: &str,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        let signed_in = self.synced.catalog.models.access.signed_in;
        match self.plugin_step_on_screen(plugin) {
            Some(step) => {
                self.advance_setup(step, plugin_steps, false, signed_in)
            }
            None => Vec::new(),
        }
    }

    fn plugin_step_on_screen(&self, plugin: &str) -> Option<SetupStep> {
        match self.route {
            Route::Setup(step @ SetupStep::Plugin { plugin: on, .. })
                if on == plugin =>
            {
                Some(step)
            }
            _ => None,
        }
    }

    /// The forge signed in: a step before the repositories on screen,
    /// its sign-in, is done, and the picker comes next.
    pub fn forge_signed_in(
        &mut self,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        let Route::Setup(step @ SetupStep::Plugin { .. }) = self.route else {
            return Vec::new();
        };
        let before = plugin_steps.iter().any(|found| {
            found.step == step && found.at == SetupAt::BeforeRepositories
        });
        if before {
            let signed_in = self.synced.catalog.models.access.signed_in;
            self.advance_setup(step, plugin_steps, false, signed_in)
        } else {
            Vec::new()
        }
    }

    /// Switches to another step of the same stage, such as another model
    /// provider, without remembering the one left; a disabled step is no
    /// change.
    pub fn select_setup_step(
        &mut self,
        step: SetupStep,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        let disabled = plugin_steps
            .iter()
            .any(|found| found.step == step && found.disabled);
        if disabled || self.route == Route::Setup(step) {
            return Vec::new();
        }
        self.route = Route::Setup(step);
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

    /// Adds repositories to the selected project, or starts a new
    /// project when none is listed.
    pub fn pick_repos(
        &mut self,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        let selected = self
            .project
            .clone()
            .filter(|id| self.synced.catalog.is_listed_project(id));
        match selected {
            Some(project) => {
                self.pick_repos_into(AddTo::Project(project), plugin_steps)
            }
            None => self.new_project(plugin_steps),
        }
    }

    /// Starts a new project: clears its name field and opens repository
    /// picking into [`AddTo::New`].
    pub fn new_project(
        &mut self,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        self.fields.project_name.clear();
        self.pick_repos_into(AddTo::New(String::new()), plugin_steps)
    }

    /// Sets the project name field on the New project / repository screen.
    pub fn set_project_name(&mut self, name: &str) {
        self.fields.project_name.set_text(name);
    }

    /// Picks repositories to clone into `into`: through the steps before
    /// the repositories (the forge's sign-in) while the forge is not
    /// signed in, then back to where the person was.
    pub fn pick_repos_into(
        &mut self,
        into: AddTo,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        self.adding_to = into;
        self.project_add_clones.clear();
        self.project_clone_requests = None;
        if matches!(self.adding_to, AddTo::Project(_)) {
            for repo in &mut self.setup.repos {
                repo.selected = false;
            }
        }
        self.switcher_open = false;
        let first = plugin_steps
            .iter()
            .find(|found| {
                found.at == SetupAt::BeforeRepositories && !found.disabled
            })
            .map(|found| found.step);
        let step = match first {
            Some(step) if !self.synced.catalog.pull_requests => step,
            _ => SetupStep::Repos,
        };
        self.setup_goal = Some(SetupGoal::Repos);
        self.navigate(Route::Setup(step))
    }

    /// Starts the repository picker from a client layout with per-attempt replies.
    pub fn pick_project_repos_scoped(
        &mut self,
        project: ProjectId,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        if !self.synced.catalog.is_listed_project(&project) {
            return Vec::new();
        }
        let events =
            self.pick_repos_into(AddTo::Project(project), plugin_steps);
        self.project_clone_requests = Some(BTreeMap::new());
        events
    }

    pub fn scoped_project_clones(&self) -> bool {
        self.project_clone_requests.is_some()
    }

    pub fn project_clone_request(&self, name: &str) -> Option<uuid::Uuid> {
        self.project_clone_requests.as_ref()?.get(name).copied()
    }

    /// The project the repositories being added go into, once named:
    /// `None` while a new project's name is blank, so a pick of several
    /// repositories never splits into a project each.
    pub fn adding_into(&self) -> Option<AddTo> {
        match &self.adding_to {
            AddTo::New(saved) => {
                let typed = self.fields.project_name.text().trim();
                let name = if typed.is_empty() {
                    saved.trim()
                } else {
                    typed
                };
                (!name.is_empty()).then(|| AddTo::New(name.to_owned()))
            }
            AddTo::Project(id)
                if !self.synced.catalog.is_listed_project(id) =>
            {
                None
            }
            into => Some(into.clone()),
        }
    }

    pub fn toggle_repo(&mut self, name: &str) {
        self.setup.toggle(name);
    }

    /// Asks the host to fetch the forge's repository list again.
    pub fn retry_repos(&mut self) -> WorkspaceEvent {
        self.setup.update(SetupUpdate::ReposLoading);
        WorkspaceEvent::RefreshRepos
    }

    /// Retries a single repository clone that failed during setup.
    pub fn retry_clone(&mut self, name: &str) -> Option<WorkspaceEvent> {
        let into = self.adding_into()?;
        let retrying = RepoClone {
            name: name.to_owned(),
            state: CloneState::Cloning {
                share: 0.0,
                detail: "retrying".into(),
            },
            id: None,
        };
        if matches!(into, AddTo::Project(_)) {
            let clone = self.project_add_clones.iter_mut().find(|entry| {
                entry.name == name
                    && matches!(entry.state, CloneState::Failed(_))
            })?;
            *clone = retrying;
        } else {
            self.setup.update(SetupUpdate::Clone(retrying));
        }
        let request = self.project_clone_requests.as_mut().map(|requests| {
            let request = uuid::Uuid::new_v4();
            requests.insert(name.to_owned(), request);
            request
        });
        Some(WorkspaceEvent::CloneRepos {
            repos: vec![name.to_owned()],
            into,
            request,
        })
    }

    /// Clones the picked repositories, or makes the new project when
    /// none is picked, then goes back to the app, or on through
    /// onboarding. Nothing happens while a new project has no name.
    pub fn clone_selected(
        &mut self,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        if self.setup.selected().any(|repo| !repo.available) {
            return Vec::new();
        }
        let Some(into) = self.adding_into() else {
            return Vec::new();
        };
        let repos: Vec<String> = self
            .setup
            .selected()
            .map(|repo| repo.name.clone())
            .collect();
        if repos.iter().collect::<HashSet<_>>().len() != repos.len() {
            return Vec::new();
        }
        if repos.is_empty() && !matches!(into, AddTo::New(_)) {
            return Vec::new();
        }
        if matches!(into, AddTo::Project(_)) {
            if !self.project_add_clones.is_empty() {
                return Vec::new();
            }
            self.project_add_clones = repos
                .iter()
                .map(|name| RepoClone {
                    name: name.clone(),
                    state: CloneState::Cloning {
                        share: 0.0,
                        detail: "starting".into(),
                    },
                    id: None,
                })
                .collect();
            let request =
                self.project_clone_requests.as_mut().map(|requests| {
                    let request = uuid::Uuid::new_v4();
                    requests.extend(
                        repos.iter().map(|name| (name.clone(), request)),
                    );
                    request
                });
            return vec![WorkspaceEvent::CloneRepos {
                repos,
                into,
                request,
            }];
        }
        for name in &repos {
            if !self.setup.clones.iter().any(|clone| &clone.name == name) {
                self.setup.clones.push(RepoClone {
                    name: name.clone(),
                    state: CloneState::Cloning {
                        share: 0.0,
                        detail: "starting".into(),
                    },
                    id: None,
                });
            }
        }
        self.adding_to = into.clone();
        let mut events = vec![if repos.is_empty() {
            let AddTo::New(name) = into else {
                unreachable!("only a new project is made with no repository")
            };
            WorkspaceEvent::CreateProject {
                name,
                request: None,
            }
        } else {
            WorkspaceEvent::CloneRepos {
                repos,
                into,
                request: None,
            }
        }];
        if self.setup_goal == Some(SetupGoal::Repos) {
            for repo in &mut self.setup.repos {
                repo.selected = false;
            }
            events.extend(self.leave_setup());
        } else {
            let signed_in = self.synced.catalog.models.access.signed_in;
            events.extend(self.advance_setup(
                SetupStep::Repos,
                plugin_steps,
                false,
                signed_in,
            ));
        }
        events
    }

    /// Skips picking repositories: back to the app when opened from it,
    /// else on through onboarding.
    pub fn skip_repos(
        &mut self,
        plugin_steps: &[PluginSetupStep],
    ) -> Vec<WorkspaceEvent> {
        if self.setup_goal == Some(SetupGoal::Repos) {
            self.leave_setup()
        } else {
            let signed_in = self.synced.catalog.models.access.signed_in;
            self.advance_setup(SetupStep::Repos, plugin_steps, false, signed_in)
        }
    }

    /// Leaves onboarding for a new run, or the inbox when there are runs.
    pub fn finish_setup(&mut self) -> Vec<WorkspaceEvent> {
        // Leaving onboarding drops a first run that still waits.
        self.first_run = None;
        for repo in &mut self.setup.repos {
            repo.selected = false;
        }
        self.back_stack.clear();
        self.route = if self.synced.runs.is_empty() {
            Route::NewRun
        } else {
            Route::inbox()
        };
        self.entered()
    }

    /// Opens or joins a collaborative editor in the active project.
    pub fn open_client_edit_session(
        &mut self,
        scope: crate::client_fields::Scope,
        base: heiko_ui_client::Revision,
        initial: &BTreeMap<String, String>,
        now: u64,
    ) -> Result<
        (crate::client_edit_sessions::Open, Option<WorkspaceEvent>),
        crate::client_edit_sessions::Error,
    > {
        use crate::client_edit_sessions::{Error, Open};

        if !self.client_edit_project(&scope) {
            return Err(Error::Invalid);
        }
        let stamp = self.hlc.tick(now);
        let opened = self.synced.crdt.open_shared_edit_session(
            scope,
            base,
            initial,
            self.hlc.replica(),
            stamp,
        )?;
        let event = match &opened {
            Open::Created { session, delta } => Some(client_edit_event(
                session.index_key(),
                stamp,
                (**delta).clone(),
            )),
            _ => None,
        };
        Ok((opened, event))
    }

    pub fn change_client_edit_text(
        &mut self,
        session: &crate::client_edit_sessions::Session,
        name: &str,
        text: String,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        if !self.client_edit_project(session.scope()) {
            return None;
        }
        let key = session.field_key(name)?;
        let stamp = self.hlc.tick(now);
        let delta = self.synced.crdt.set_shared_edit_text(
            session,
            name,
            text,
            self.hlc.replica(),
            stamp,
        )?;
        Some(client_edit_event(key, stamp, delta))
    }

    pub fn cancel_client_edit_session(
        &mut self,
        session: &crate::client_edit_sessions::Session,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        if !self.client_edit_project(session.scope()) {
            return None;
        }
        let stamp = self.hlc.tick(now);
        let delta = self.synced.crdt.cancel_shared_edit_session(
            session,
            self.hlc.replica(),
            stamp,
        )?;
        Some(client_edit_event(session.index_key(), stamp, delta))
    }

    /// Records native confirmation as a synchronized display marker.
    pub fn mark_client_form_saved(
        &mut self,
        saved: &crate::client_saved_frontier::SavedForm,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let stamp = self.hlc.tick(now);
        let (key, delta) = self.synced.crdt.mark_client_form_saved(
            saved,
            self.hlc.replica(),
            stamp,
        )?;
        Some(client_edit_event(key, stamp, *delta))
    }

    fn client_edit_project(&self, scope: &crate::client_fields::Scope) -> bool {
        self.active_project_id().as_ref().map(ProjectId::as_str)
            == Some(scope.project.as_str())
    }

    // The collaborative composer draft.

    /// The key of the draft the composer writes on this screen
    /// ([`crate::class_a::ClassAState::drafts`]); `None` where the
    /// composer does not show.
    ///
    /// - `Route::Run(run)` and `Route::Inbox` (for its previewed run) share
    ///   `draft.run.<run>`.
    /// - `Route::NewRun` scopes drafts per active project as
    ///   `draft.new.<project>`, falling back to unscoped `draft.new` only
    ///   when no project is selected or listed (legacy `draft.new` is never
    ///   copied into project-scoped slots).
    /// - `Route::Issue { issue }` uses `draft.issue.<issue>`.
    pub fn composer_draft_key(&self) -> Option<String> {
        match &self.route {
            Route::Run(run) => Some(format!("draft.run.{run}")),
            Route::Inbox { .. } => self
                .inbox_preview_run()
                .map(|run| format!("draft.run.{run}")),
            Route::NewRun => match self.active_project_id() {
                Some(project) if !project.0.is_empty() => {
                    Some(format!("draft.new.{}", project.0))
                }
                _ => Some("draft.new".to_owned()),
            },
            Route::Issue { issue } => Some(format!("draft.issue.{issue}")),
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
        self.composer_draft_key_loaded = key.clone();
        let Some(key) = key else {
            return;
        };
        let target = self
            .synced
            .crdt
            .draft_value(COMPOSER_DRAFT_PLUGIN, &key)
            .flatten()
            .unwrap_or("")
            .to_owned();
        if !route_changed && target == self.composer_draft_shown {
            return;
        }
        self.composer_draft_shown = target.clone();
        if self.fields.composer.text() != target {
            self.keep_composing();
            if route_changed {
                self.fields.composer.set_text(target);
            } else {
                self.fields.composer.replace_text_keeping_selection(target);
            }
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
        let synced = &mut *self.synced;
        synced.crdt.project_ui(&mut synced.ui_state);
        self.sync_composer_draft();
        Some(WorkspaceEvent::Ui {
            event: UiEvent {
                plugin: COMPOSER_DRAFT_PLUGIN.to_owned(),
                key,
                value: None,
            },
            class_a: Some(ClassAStamp::new(self.hlc.tick(now), Some(delta))),
        })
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
    /// the Class A CRDT, and returns the [`WorkspaceEvent::Ui`] carrying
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
        let stamp = self.hlc.tick(now);
        let delta = self.synced.crdt.set_ui(
            event.plugin.clone(),
            event.key.clone(),
            event.value.clone(),
            self.hlc.replica(),
            stamp,
        );
        self.synced.ui_state.apply(&event);
        let synced = &mut *self.synced;
        synced.crdt.project_ui(&mut synced.ui_state);
        WorkspaceEvent::Ui {
            event,
            class_a: Some(ClassAStamp::new(stamp, Some(delta))),
        }
    }

    /// Writes `text` as the collaborative draft `(plugin, key)` at `now`,
    /// an empty string clearing it, and returns the causal Class A
    /// [`WorkspaceEvent::Ui`] delta; returns `None` when the draft already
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
        let value =
            (!text.is_empty()).then_some(serde_json::Value::String(text));
        let event = UiEvent {
            plugin: plugin.clone(),
            key: key.clone(),
            value: value.clone(),
        };
        let stamp = self.hlc.tick(now);
        let delta = self.synced.crdt.set_ui(
            plugin,
            key,
            value,
            self.hlc.replica(),
            stamp,
        );
        let synced = &mut *self.synced;
        synced.crdt.project_ui(&mut synced.ui_state);
        (!delta.is_empty()).then(|| WorkspaceEvent::Ui {
            event,
            class_a: Some(ClassAStamp::new(stamp, Some(delta))),
        })
    }

    /// Writes `text` as the draft `key`, an empty text clearing it, and
    /// returns the event carrying its delta; `None` when nothing changed.
    fn set_composer_draft(
        &mut self,
        key: String,
        text: String,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let value =
            (!text.is_empty()).then_some(serde_json::Value::String(text));
        let event = UiEvent {
            plugin: COMPOSER_DRAFT_PLUGIN.to_owned(),
            key: key.clone(),
            value: value.clone(),
        };
        let stamp = self.hlc.tick(now);
        let delta = self.synced.crdt.set_ui(
            COMPOSER_DRAFT_PLUGIN,
            key,
            value,
            self.hlc.replica(),
            stamp,
        );
        let synced = &mut *self.synced;
        synced.crdt.project_ui(&mut synced.ui_state);
        (!delta.is_empty()).then(|| WorkspaceEvent::Ui {
            event,
            class_a: Some(ClassAStamp::new(stamp, Some(delta))),
        })
    }
}

fn client_edit_event(
    key: String,
    stamp: heiko_crdt::dot::Hlc,
    delta: ClassAState,
) -> WorkspaceEvent {
    WorkspaceEvent::Ui {
        event: UiEvent {
            plugin: crate::client_edit_sessions::NAMESPACE.to_owned(),
            key,
            value: None,
        },
        class_a: Some(ClassAStamp::new(stamp, Some(delta))),
    }
}

#[cfg(test)]
mod inbox_scope_tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::RepoId;

    use super::*;
    use crate::{
        catalog::{Catalog, Project, Repo},
        view::{Item, RunStatus},
    };

    #[test]
    fn saving_a_draft_preserves_a_delayed_peer_edit() {
        let key = "draft.new.project".to_owned();
        let mut desktop =
            HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([2; 16]));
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

    fn catalog_two_projects() -> Catalog {
        let mut catalog = Catalog::default();
        catalog.projects.push(Project::new("heiko", "Heiko", []));
        catalog
            .projects
            .push(Project::new("docbert", "Docbert", []));
        catalog.repos.push(Repo {
            id: RepoId("repo-heiko".into()),
            name: "heiko".into(),
            project: ProjectId::from("heiko"),
            trunk: Some("main".into()),
            ..Repo::default()
        });
        catalog.repos.push(Repo {
            id: RepoId("repo-docbert".into()),
            name: "docbert".into(),
            project: ProjectId::from("docbert"),
            trunk: Some("main".into()),
            ..Repo::default()
        });
        catalog
    }

    fn waiting_run(id: &str, project: &str, repo: Option<&str>) -> RunView {
        let mut run = RunView::new(RunId(id.into()), id, "coder", "test");
        run.project = ProjectId::from(project);
        if let Some(repo_id) = repo {
            run.repos.push(RepoId(repo_id.into()));
        }
        run.status = RunStatus::Running;
        run.items.push(Item::Text("Waiting for reply".into()));
        run
    }

    #[test]
    fn inbox_is_scoped_to_active_project_including_repo_resolved_runs() {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        ws.apply(&HostUpdate::Catalog(Box::new(catalog_two_projects())), 1);
        // `heiko-via-repo` leaves `run.project` empty so it must resolve via `repo-heiko`.
        ws.apply(
            &HostUpdate::Run(Box::new(waiting_run(
                "heiko-via-repo",
                "",
                Some("repo-heiko"),
            ))),
            2,
        );
        ws.apply(
            &HostUpdate::Run(Box::new(waiting_run(
                "docbert-run",
                "docbert",
                Some("repo-docbert"),
            ))),
            3,
        );

        ws.select_project(&ProjectId::from("heiko"));
        let waiting: Vec<&str> = ws
            .synced
            .runs
            .iter()
            .filter(|r| ws.run_in_inbox(r))
            .map(|r| r.id.0.as_ref())
            .collect();
        assert_eq!(waiting, vec!["heiko-via-repo"]);
        assert_eq!(
            ws.inbox_preview_run(),
            Some(RunId("heiko-via-repo".into()))
        );
        assert_eq!(
            ws.composer_target_run(),
            Some(RunId("heiko-via-repo".into()))
        );

        // Select an explicit item in Heiko, then switch to Docbert: preview & composer
        // target must switch to Docbert and never silently target Heiko.
        ws.navigate(Route::Inbox {
            done: false,
            item: Some("inbox-heiko-via-repo".into()),
        });
        ws.select_project(&ProjectId::from("docbert"));
        let waiting: Vec<&str> = ws
            .synced
            .runs
            .iter()
            .filter(|r| ws.run_in_inbox(r))
            .map(|r| r.id.0.as_ref())
            .collect();
        assert_eq!(waiting, vec!["docbert-run"]);
        assert_eq!(ws.inbox_preview_run(), Some(RunId("docbert-run".into())));
        assert_eq!(ws.composer_target_run(), Some(RunId("docbert-run".into())));
    }

    #[hegel::test(test_cases = 100)]
    fn project_scoped_inbox_never_leaks_across_projects(tc: TestCase) {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([2; 16]));
        ws.apply(&HostUpdate::Catalog(Box::new(catalog_two_projects())), 1);
        let heiko_has_run = tc.draw(gs::booleans());
        let docbert_has_run = tc.draw(gs::booleans());
        if heiko_has_run {
            ws.apply(
                &HostUpdate::Run(Box::new(waiting_run(
                    "r-heiko",
                    "",
                    Some("repo-heiko"),
                ))),
                2,
            );
        }
        if docbert_has_run {
            ws.apply(
                &HostUpdate::Run(Box::new(waiting_run(
                    "r-docbert",
                    "docbert",
                    Some("repo-docbert"),
                ))),
                3,
            );
        }

        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
        for _ in 0..steps {
            let action = tc.draw(gs::integers::<u8>().max_value(3));
            match action {
                0 => {
                    ws.select_project(&ProjectId::from("heiko"));
                }
                1 => {
                    ws.select_project(&ProjectId::from("docbert"));
                }
                2 => {
                    let target = tc.draw(gs::sampled_from(vec![
                        "inbox-r-heiko",
                        "inbox-r-docbert",
                    ]));
                    ws.navigate(Route::Inbox {
                        done: false,
                        item: Some(target.to_owned()),
                    });
                }
                _ => {
                    let done = tc.draw(gs::booleans());
                    ws.navigate(Route::Inbox { done, item: None });
                }
            }

            let active = ws.active_project_id().expect("active project");
            for run in &ws.synced.runs {
                if ws.run_in_inbox(run) {
                    assert_eq!(ws.project_of(run), active);
                }
                if ws.run_in_inbox_done(run) {
                    assert_eq!(ws.project_of(run), active);
                    assert!(!ws.run_in_inbox(run));
                }
            }
            if let Some(preview_id) = ws.inbox_preview_run() {
                let preview = ws
                    .synced
                    .runs
                    .iter()
                    .find(|r| r.id == preview_id)
                    .expect("preview run exists");
                assert_eq!(ws.project_of(preview), active);
                assert!(ws.run_in_inbox(preview));
            }
            if matches!(ws.route(), Route::Inbox { .. }) {
                assert_eq!(ws.composer_target_run(), ws.inbox_preview_run());
            }
        }
    }
}

/// A plugin's UI writes go through the Class A CRDT (the MCP editor that
/// closed as the person typed in it).
#[cfg(test)]
mod plugin_ui_tests {
    use hegel::{TestCase, generators as gs};
    use heiko_crdt::dot::Hlc;
    use serde_json::{Value, json};

    use super::*;
    use crate::class_a::ClassAState;

    const PLUGIN: &str = "heiko-mcp";

    /// The computer's echo of an earlier write: `key` set to `value` at
    /// `millis` by another replica.
    fn echo(key: &str, value: Option<Value>, millis: u64) -> HostUpdate {
        let mut host = ClassAState::new();
        let delta = host.set_ui(
            PLUGIN,
            key,
            value,
            ReplicaId::from_bytes([9; 16]),
            Hlc {
                millis,
                logical: 0,
                replica: ReplicaId::from_bytes([9; 16]),
            },
        );
        HostUpdate::ClassADelta(Box::new(delta))
    }

    fn shown(ws: &HeadlessWorkspace, key: &str) -> Option<Value> {
        ws.synced.ui_state.get(PLUGIN, key).cloned()
    }

    /// The editor opened after the computer echoed it closed stays open
    /// when a draft is typed: the echo is older than the opening.
    #[test]
    fn an_older_echo_never_closes_what_was_opened_since() {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        ws.apply(&echo("editor", None, 1_000), 1);
        let opened =
            ws.set_plugin_ui(PLUGIN, "editor", Some(json!({})), 2_000_000_000);
        assert!(matches!(
            opened,
            WorkspaceEvent::Ui {
                class_a: Some(_),
                ..
            }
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
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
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
}
