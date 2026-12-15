//! Toolkit-free workspace state, events, CRDT replica reducer, turn flows,
//! landing cards, per-run UI presentation table, and [`headless::HeadlessWorkspace`].

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::dot::Hlc;
use heiko_ui_plugin::vcs::Landing;

use crate::{
    class_a::ClassAState,
    models::ModelChoice,
    pairing::PairRequest,
    view::RunView,
};

pub mod flow;
pub mod headless;
pub mod landing_card;
pub mod replica;
pub mod run_ui;
pub mod synced;

pub use flow::RunFlows;
pub use landing_card::LandingCards;
pub use replica::{RemoteApplied, ReplicaOutcome};
pub use run_ui::{RunUiState, RunUiTable};
pub use synced::{AppliedEvent, AppliedUpdate, Replica, ReplicaRole, Synced};

/// Maximum number of cached branch-comparison diffs held in memory.
pub const MAX_BRANCH_CODE: usize = 16;

/// What the composer says while its message starts a run.
pub const NEW_RUN_PLACEHOLDER: &str =
    "Describe a change, paste an issue, or @ a file";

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

/// How many replies `run` has: its texts from the model.
pub fn replies(run: &RunView) -> usize {
    run.items
        .iter()
        .filter(|item| matches!(item, crate::view::Item::Text(_)))
        .count()
}

/// `run`'s transcript up to the end of `turn`, for a fork after it.
pub fn inherited_items(run: &RunView, turn: u32) -> Vec<crate::view::Item> {
    let end = run.items.iter().position(|item| {
        matches!(item, crate::view::Item::TurnEnd { turn: t } if *t == turn)
    });
    end.map_or_else(Vec::new, |end| run.items[..=end].to_vec())
}

mod cbor_skip_pair {
    use minicbor::{Decoder, Encoder};

    use crate::pairing::PairRequest;

    pub fn encode<C, W: minicbor::encode::Write>(
        _value: &PairRequest,
        _e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        Err(minicbor::encode::Error::message(
            "WorkspaceEvent::Pair cannot be CBOR-encoded",
        ))
    }

    pub fn decode<C>(
        _d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<PairRequest, minicbor::decode::Error> {
        Err(minicbor::decode::Error::message(
            "WorkspaceEvent::Pair cannot be CBOR-decoded",
        ))
    }
}

mod cbor_pathbuf {
    use std::path::{Path, PathBuf};

    use minicbor::{Decoder, Encoder};

    pub fn encode<C, W: minicbor::encode::Write>(
        value: &Path,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        let s = value.to_str().ok_or_else(|| {
            minicbor::encode::Error::message("non-UTF-8 PathBuf")
        })?;
        e.str(s)?;
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<PathBuf, minicbor::decode::Error> {
        Ok(PathBuf::from(d.str()?))
    }
}

/// Causal Class A metadata carried directly on a Class A [`WorkspaceEvent`].
#[derive(
    Debug,
    Clone,
    PartialEq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ClassAStamp {
    #[n(0)]
    pub stamp: Hlc,
    #[n(1)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<Box<ClassAState>>,
}

impl ClassAStamp {
    pub fn new(stamp: Hlc, delta: Option<ClassAState>) -> Self {
        Self {
            stamp,
            delta: delta.map(Box::new),
        }
    }
}

/// What the user asked for. The host subscribes and acts on these.
#[derive(
    Debug,
    Clone,
    PartialEq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum WorkspaceEvent {
    /// A plugin's UI state changed here: the host keeps it, and every
    /// interface shows it (ADR 0045).
    #[n(0)]
    Ui {
        #[n(0)]
        event: heiko_ui_plugin::UiEvent,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Remote peer's full Class A CRDT state received for heartbeat
    /// anti-entropy reconciliation (ADR 0072).
    #[n(1)]
    SyncClassA(#[n(0)] Box<ClassAState>),
    /// Start a new run with this prompt, on this model, in `project`
    /// (ADR 0076).
    #[n(2)]
    NewRun {
        #[n(0)]
        prompt: String,
        #[n(1)]
        model: ModelChoice,
        #[n(2)]
        project: heiko_ui_plugin::ProjectId,
        /// Images that go with the prompt.
        #[n(3)]
        #[serde(default)]
        images: Vec<heiko_ai::message::ImageContent>,
        /// The id of the issue the run works on (ADR 0075); none starts
        /// it on none.
        #[n(4)]
        #[serde(default)]
        issue: Option<String>,
        /// The asking interface's launch ([`crate::launch::Launch`]),
        /// which the host echoes on the run it starts
        /// ([`crate::view::RunView::fork_request`]). The same request
        /// sent again starts no second run.
        #[n(5)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The projects the sidebar shows open, to open them the same way
    /// next time.
    #[n(3)]
    OpenProjects(#[n(0)] Vec<heiko_ui_plugin::ProjectId>),
    /// Stop listing the project. Its runs and its repositories'
    /// checkouts stay.
    #[n(4)]
    HideProject {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Create a new project with 0 repositories (ADR 0076).
    #[n(5)]
    CreateProject {
        #[n(0)]
        name: String,
        /// Window-local operation that receives a correlated outcome.
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Give the project another name. Its id stays.
    #[n(6)]
    RenameProject {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        name: String,
    },
    /// Remove the repository from its project, which keeps another. Its
    /// runs and checkout stay.
    #[n(7)]
    RemoveRepo {
        #[n(0)]
        repo: String,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<RepoOperation>,
    },
    /// Move the repository into another project: it leaves the one it
    /// was in, which goes with its last repository.
    #[n(8)]
    MoveRepo {
        #[n(0)]
        repo: String,
        #[n(1)]
        project: heiko_ui_plugin::ProjectId,
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<RepoOperation>,
    },
    /// Bring new commits into the repository from its source.
    #[n(9)]
    UpdateRepo {
        #[n(0)]
        repo: String,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<RepoOperation>,
    },
    /// A plugin's UI asks its host half to carry out `action`.
    #[n(10)]
    PluginAct {
        #[n(0)]
        plugin: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json")]
        action: serde_json::Value,
        /// The phone's call that asked, if one did (ADR 0046).
        #[n(2)]
        asker: Option<u64>,
        /// The native setup contribution that may receive this action's reply.
        #[n(3)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup_scope: Option<String>,
        /// An interface waiting for the action to finish, even without a reply.
        #[n(4)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// A phone's click, command or key for a plugin, which the computer
    /// carries out where the phone drew it (ADR 0046).
    #[n(11)]
    PluginCall {
        #[n(0)]
        id: u64,
        #[n(1)]
        plugin: String,
        #[n(2)]
        origin: crate::plugins::Origin,
        #[n(3)]
        layout: heiko_ui_plugin::wire::Layout,
        #[n(4)]
        call: crate::plugins::PluginCall,
    },
    /// A phone asks the computer for the plugins' views it drew without
    /// (ADR 0046).
    #[n(12)]
    AskViews(#[n(0)] Vec<heiko_ui_plugin::wire::ViewKey>),
    /// A phone no longer draws these views (ADR 0046).
    #[n(13)]
    DropViews(#[n(0)] Vec<heiko_ui_plugin::wire::ViewKey>),
    /// A tree's image asks its plugin's host half for the picture `key`
    /// with `action` (ADR 0045).
    #[n(14)]
    PluginFetch {
        #[n(0)]
        plugin: String,
        #[n(1)]
        key: String,
        #[cbor(n(2), with = "heiko_ai::cbor_json")]
        action: serde_json::Value,
    },
    /// Save a plugin's settings: everywhere, or as `project`'s own copy.
    /// No settings drops the project's copy (ADR 0029).
    #[n(15)]
    PluginSettings {
        #[n(0)]
        plugin: String,
        #[n(1)]
        project: Option<String>,
        #[cbor(n(2), with = "heiko_ai::cbor_json::option")]
        settings: Option<serde_json::Value>,
    },
    /// Store `body` as `plugin`'s record with `run`; every interface
    /// folds it once stored.
    #[n(16)]
    PluginRecord {
        #[n(0)]
        run: RunId,
        #[n(1)]
        plugin: String,
        #[cbor(n(2), with = "heiko_ai::cbor_json")]
        body: serde_json::Value,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Close the conversation: it leaves the sidebar (History keeps it),
    /// and stops if it is going. A message to it opens it again.
    #[n(17)]
    CloseRun {
        #[n(0)]
        run: RunId,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// The person's message to a run. The host decides what it does,
    /// as the run is when it arrives: a run that is going reads it
    /// before its next turn (`Run::steer`); a finished one goes on with
    /// it, on `model`.
    #[n(18)]
    Say {
        #[n(0)]
        run: RunId,
        #[n(1)]
        text: String,
        /// Correlates delivery with the interface that sent this message.
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        #[n(3)]
        model: ModelChoice,
        /// Images that go with the text.
        #[n(4)]
        #[serde(default)]
        images: Vec<heiko_ai::message::ImageContent>,
        #[n(5)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// The bytes of an image the person sent `run`, which an interface
    /// draws. The host answers with [`crate::update::HostUpdate::Picture`].
    #[n(19)]
    Picture {
        #[n(0)]
        run: RunId,
        #[n(1)]
        picture: crate::view::Picture,
    },
    #[n(20)]
    Cancel {
        #[n(0)]
        run: RunId,
    },
    /// Fork the run after `turn` (its latest turn when `None`): a new
    /// run on `prompt`, from that turn's conversation and code.
    #[n(21)]
    Fork {
        #[n(0)]
        run: RunId,
        #[n(1)]
        turn: Option<u32>,
        /// Identifies the requesting interface's fork, if it wants to open it.
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        #[n(3)]
        prompt: String,
        #[n(4)]
        model: ModelChoice,
        /// Images that go with the prompt.
        #[n(5)]
        #[serde(default)]
        images: Vec<heiko_ai::message::ImageContent>,
    },
    /// Make `choice` `agent`'s model when a run does not pick one.
    #[n(22)]
    SetDefaultModel {
        #[n(0)]
        agent: String,
        #[n(1)]
        choice: ModelChoice,
        /// If selected from the live Models page, require this provider at dispatch.
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog_provider: Option<String>,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Leave the model out of the picker, or show it again.
    #[n(23)]
    HideModel {
        #[n(0)]
        id: String,
        #[n(1)]
        hidden: bool,
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Keep this branch of a fork and drop the others.
    #[n(24)]
    KeepBranch {
        #[n(0)]
        run: RunId,
    },
    /// Say what landing this child run on its parent would do.
    #[n(25)]
    PreviewLanding {
        #[n(0)]
        run: RunId,
    },
    /// Land this child run on its parent, then close it (ADR 0009):
    /// one that works in several repositories lands in each at once
    /// (ADR 0076).
    #[n(26)]
    Land {
        #[n(0)]
        run: RunId,
    },
    /// Drop this child run: abandon its own changes and close it.
    #[n(27)]
    DropChild {
        #[n(0)]
        run: RunId,
    },
    /// Take this chat out of its parent's landing queue.
    #[n(28)]
    Unqueue {
        #[n(0)]
        run: RunId,
    },
    /// Start heiko's turn on this main chat again, to resolve what its
    /// last turn left in conflict.
    #[n(29)]
    ResolveAgain {
        #[n(0)]
        main: RunId,
    },
    /// The person will resolve this main chat's conflicts themselves:
    /// the card goes, and the mark stays until main is clean.
    #[n(30)]
    DismissConflicts {
        #[n(0)]
        main: RunId,
    },
    /// Run a query against the store.
    #[n(31)]
    Query {
        #[n(0)]
        sql: String,
    },
    /// Pair this phone with the heiko on a computer, or reach it again.
    /// Handled on the phone, never sent up.
    #[n(32)]
    #[serde(skip)]
    Pair(#[cbor(n(0), with = "cbor_skip_pair")] PairRequest),
    /// Go on with a run heiko closing cut off, in its workspace, with
    /// heiko's message saying so. The host answers with a
    /// [`crate::update::HostUpdate::HeikoTurn`], or `resume_failed`.
    #[n(33)]
    ResumeCutOff {
        #[n(0)]
        run: RunId,
    },
    /// Fetch the forge's repository list again during setup.
    #[n(34)]
    RefreshRepos,
    /// Clone these repositories (`owner/name`) into heiko's storage,
    /// each into the project `into` says.
    #[n(35)]
    CloneRepos {
        #[n(0)]
        repos: Vec<String>,
        #[n(1)]
        into: AddTo,
        #[cbor(n(2), with = "crate::setup::cbor_opt_uuid")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<uuid::Uuid>,
    },
    /// The person reached the end of first-run setup, with these
    /// repositories picked: plugins' host halves hear it
    /// (`HostHalf::setup_finished`). Said once.
    #[n(36)]
    SetupFinished {
        #[n(0)]
        repos: Vec<heiko_ui_plugin::points::SetupRepo>,
    },
    /// Write a pull request draft from the run.
    #[n(37)]
    PreparePullRequest {
        #[n(0)]
        run: RunId,
    },
    /// Diff the code of a run and its fork.
    #[n(38)]
    CompareCode {
        #[n(0)]
        main: RunId,
        #[n(1)]
        fork: RunId,
    },
    /// Push the run's branch(es) and open the pull request set (or ship
    /// local bookmarks).
    #[n(39)]
    CreatePullRequest {
        #[n(0)]
        run: RunId,
        #[n(1)]
        title: String,
        #[n(2)]
        body: String,
        #[n(3)]
        draft: bool,
        #[n(4)]
        keep_pushing: bool,
        #[n(5)]
        reviewers: Vec<String>,
        #[n(6)]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sibling_edits: Vec<crate::pull_request::PrDraftEdit>,
    },
    /// Merge all open pull requests in `run`'s PR set on the forge (ADR 0077).
    #[n(40)]
    MergePullRequest {
        #[n(0)]
        run: RunId,
    },
    /// Exclude or re-include a top-level run from `project`'s workspace
    /// (ADR 0078 §2).
    #[n(41)]
    SetRunWorkspaceExcluded {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        run: RunId,
        #[n(2)]
        excluded: bool,
    },
    /// Snapshot and refresh `project`'s workspace on route entry or focus
    /// (ADR 0078 §3).
    #[n(42)]
    RefreshProjectWorkspace {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
    },
    /// Fold all local edits in `project`'s workspace into a new commit on
    /// `target_run` (or queue while `target_run` is mid-turn, ADR 0078 §4.2).
    #[n(43)]
    MoveWorkspaceToRun {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        target_run: RunId,
        #[n(2)]
        title: String,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Cancel a queued `Move to run` patch before the target run's turn ends
    /// (ADR 0078 §4.2).
    #[n(44)]
    CancelQueuedWorkspaceRoute {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
    },
    /// Extract local edits from `project`'s workspace into a new top-level run
    /// off `main` (ADR 0078 §4.3).
    #[n(45)]
    StartRunFromWorkspace {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        title: String,
        #[n(2)]
        model: ModelChoice,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Fork `parent_run` with the local edits from `project`'s workspace when
    /// those edits depend on `parent_run` (ADR 0078 §4.3).
    #[n(46)]
    ForkRunFromWorkspaceDependency {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        parent_run: RunId,
        #[n(2)]
        title: String,
        #[n(3)]
        model: ModelChoice,
        #[n(4)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Dismiss the sibling-dependency prompt in `project`'s workspace
    /// (ADR 0078 §4.3).
    #[n(47)]
    DismissWorkspaceDependency {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
    },
    /// Discard all uncommitted local edits above `project`'s workspace merge
    /// (ADR 0078 §6), bound to `expected` when confirmed from the UI.
    #[n(48)]
    DiscardWorkspaceEdits {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<crate::project_workspace::WorkspaceDiscardScope>,
    },
    /// Fetch `origin` and rebase clean idle runs in `project`'s workspace onto
    /// the updated `main` (ADR 0078 §4.1).
    #[n(49)]
    UpdateProjectFromMain {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
    },
    /// Rebase and resolve a `main`-conflicted run in `project` (ADR 0078 §4.1).
    #[n(50)]
    RebaseConflictedWorkspaceRun {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        run: RunId,
    },
    /// Resolve integration conflicts in `project`'s workspace with an agent
    /// (ADR 0078 §5).
    #[n(51)]
    ResolveWorkspaceConflictsWithAgent {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        model: ModelChoice,
    },
    /// Manually fold a resolved file (or an explicit markerless choice) into
    /// `project`'s integrated workspace commit `M` without an agent.
    #[n(52)]
    ApplyManualWorkspaceResolution {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        repo: String,
        #[n(2)]
        path: String,
        #[n(3)]
        choice: heiko_ui_plugin::vcs::ManualConflictChoice,
    },
    /// Load the full unified `FileDiff` for `(repo, path)` in `project`'s
    /// combined workspace diff against `main` (ADR 0078 §6).
    #[n(53)]
    LoadProjectWorkspaceFileDiff {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        repo: String,
        #[n(2)]
        path: String,
        #[n(3)]
        #[serde(default)]
        diff_key: (String, String),
    },
    /// Open a local terminal in `project`'s workspace directory (or a specific
    /// repository subdirectory, ADR 0078 §1).
    #[n(54)]
    OpenProjectTerminal {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        repo: Option<String>,
    },
    /// Open `project`'s workspace (and optional `(repo, path)` file) in the
    /// person's local editor (ADR 0078 §1).
    #[n(55)]
    OpenProjectInEditor {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        file: Option<(String, String)>,
    },
    /// Manually sync the live model catalogs across all signed-in providers,
    /// replacing cached catalogs on success and keeping the last cache offline.
    #[n(56)]
    RefreshModels,
    /// Adds a Git or Jujutsu folder selected on the host computer.
    #[n(57)]
    AddLocalRepo {
        #[n(0)]
        request: String,
        #[cbor(n(1), with = "cbor_pathbuf")]
        folder: std::path::PathBuf,
        #[n(2)]
        project: heiko_ui_plugin::ProjectId,
    },
}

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

/// The project a repository being added goes into.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum AddTo {
    /// A project of its own, under the repository's name.
    #[default]
    #[n(0)]
    Own,
    /// A new project of this name, which the repositories added
    /// together share: the first is its home.
    #[n(1)]
    New(#[n(0)] String),
    /// A project there already.
    #[n(2)]
    Project(#[n(0)] heiko_ui_plugin::ProjectId),
}

/// What an onboarding step opened from the app is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupGoal {
    /// Clone repositories from where they are hosted.
    Repos,
}

/// A dialog over the app.
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub title: String,
    pub message: String,
}

/// Where a model picker's choice goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerTarget {
    /// The next run the composer starts.
    Next,
    /// The fork being written.
    Fork,
    /// An open conversation's next message.
    Run(RunId),
    /// An agent's default.
    Default(String),
}

/// How far the system's bars reach into the window, in pixels: a
/// phone's status bar from the top, its navigation bar from the bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SystemBars {
    pub top: f32,
    pub bottom: f32,
}

/// Where landing a child run stands.
#[derive(
    Debug,
    Clone,
    PartialEq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum LandingState {
    /// Waiting for the host's preview.
    #[n(0)]
    Previewing,
    /// What landing would do, or why it cannot.
    #[n(1)]
    Preview(#[n(0)] Result<Landing, String>),
    /// Landing now.
    #[n(2)]
    Landing,
    /// Asking before dropping the child.
    #[n(3)]
    ConfirmDrop,
    /// Dropping now.
    #[n(4)]
    Dropping,
}

/// The repository and ownership checked when a window requested an operation.
/// Its request ID lets a window correlate one completion with one attempt.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RepoOperation {
    #[n(0)]
    pub repository: heiko_ui_plugin::RepoId,
    #[n(1)]
    pub owner: heiko_ui_plugin::ProjectId,
    #[cbor(n(2), with = "heiko_crdt::canonical::cbor::uuid")]
    pub request: uuid::Uuid,
}
