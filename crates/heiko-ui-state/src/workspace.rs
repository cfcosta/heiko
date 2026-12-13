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

/// Causal Class A metadata carried directly on a Class A [`WorkspaceEvent`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClassAStamp {
    pub stamp: Hlc,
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
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum WorkspaceEvent {
    /// A plugin's UI state changed here: the host keeps it, and every
    /// interface shows it (ADR 0045).
    Ui {
        event: heiko_ui_plugin::UiEvent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Remote peer's full Class A CRDT state received for heartbeat
    /// anti-entropy reconciliation (ADR 0072).
    SyncClassA(Box<ClassAState>),
    /// Start a new run with this prompt, on this model, in `project`
    /// (ADR 0076).
    NewRun {
        prompt: String,
        model: ModelChoice,
        project: heiko_ui_plugin::ProjectId,
        /// Images that go with the prompt.
        #[serde(default)]
        images: Vec<heiko_ai::message::ImageContent>,
        /// The id of the issue the run works on (ADR 0075); none starts
        /// it on none.
        #[serde(default)]
        issue: Option<String>,
        /// The asking interface's launch ([`crate::launch::Launch`]),
        /// which the host echoes on the run it starts
        /// ([`crate::view::RunView::fork_request`]). The same request
        /// sent again starts no second run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The projects the sidebar shows open, to open them the same way
    /// next time.
    OpenProjects(Vec<heiko_ui_plugin::ProjectId>),
    /// Stop listing the project. Its runs and its repositories'
    /// checkouts stay.
    HideProject {
        project: heiko_ui_plugin::ProjectId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Create a new project with 0 repositories (ADR 0076).
    CreateProject {
        name: String,
        /// Window-local operation that receives a correlated outcome.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Give the project another name. Its id stays.
    RenameProject {
        project: heiko_ui_plugin::ProjectId,
        name: String,
    },
    /// Remove the repository from its project, which keeps another. Its
    /// runs and checkout stay.
    RemoveRepo {
        repo: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<RepoOperation>,
    },
    /// Move the repository into another project: it leaves the one it
    /// was in, which goes with its last repository.
    MoveRepo {
        repo: String,
        project: heiko_ui_plugin::ProjectId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<RepoOperation>,
    },
    /// Bring new commits into the repository from its source.
    UpdateRepo {
        repo: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<RepoOperation>,
    },
    /// A plugin's UI asks its host half to carry out `action`.
    PluginAct {
        plugin: String,
        action: serde_json::Value,
        /// The phone's call that asked, if one did (ADR 0046).
        asker: Option<u64>,
        /// The native setup contribution that may receive this action's reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup_scope: Option<String>,
        /// An interface waiting for the action to finish, even without a reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// A phone's click, command or key for a plugin, which the computer
    /// carries out where the phone drew it (ADR 0046).
    PluginCall {
        id: u64,
        plugin: String,
        origin: crate::plugins::Origin,
        layout: heiko_ui_plugin::wire::Layout,
        call: crate::plugins::PluginCall,
    },
    /// A phone asks the computer for the plugins' views it drew without
    /// (ADR 0046).
    AskViews(Vec<heiko_ui_plugin::wire::ViewKey>),
    /// A phone no longer draws these views (ADR 0046).
    DropViews(Vec<heiko_ui_plugin::wire::ViewKey>),
    /// A tree's image asks its plugin's host half for the picture `key`
    /// with `action` (ADR 0045).
    PluginFetch {
        plugin: String,
        key: String,
        action: serde_json::Value,
    },
    /// Save a plugin's settings: everywhere, or as `project`'s own copy.
    /// No settings drops the project's copy (ADR 0029).
    PluginSettings {
        plugin: String,
        project: Option<String>,
        settings: Option<serde_json::Value>,
    },
    /// Store `body` as `plugin`'s record with `run`; every interface
    /// folds it once stored.
    PluginRecord {
        run: RunId,
        plugin: String,
        body: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Close the conversation: it leaves the sidebar (History keeps it),
    /// and stops if it is going. A message to it opens it again.
    CloseRun {
        run: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// The person's message to a run. The host decides what it does,
    /// as the run is when it arrives: a run that is going reads it
    /// before its next turn (`Run::steer`); a finished one goes on with
    /// it, on `model`.
    Say {
        run: RunId,
        text: String,
        /// Correlates delivery with the interface that sent this message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        model: ModelChoice,
        /// Images that go with the text.
        #[serde(default)]
        images: Vec<heiko_ai::message::ImageContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// The bytes of an image the person sent `run`, which an interface
    /// draws. The host answers with [`crate::update::HostUpdate::Picture`].
    Picture {
        run: RunId,
        picture: crate::view::Picture,
    },
    Cancel {
        run: RunId,
    },
    /// Fork the run after `turn` (its latest turn when `None`): a new
    /// run on `prompt`, from that turn's conversation and code.
    Fork {
        run: RunId,
        turn: Option<u32>,
        /// Identifies the requesting interface's fork, if it wants to open it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        prompt: String,
        model: ModelChoice,
        /// Images that go with the prompt.
        #[serde(default)]
        images: Vec<heiko_ai::message::ImageContent>,
    },
    /// Make `choice` `agent`'s model when a run does not pick one.
    SetDefaultModel {
        agent: String,
        choice: ModelChoice,
        /// If selected from the live Models page, require this provider at dispatch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog_provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Leave the model out of the picker, or show it again.
    HideModel {
        id: String,
        hidden: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// Keep this branch of a fork and drop the others.
    KeepBranch {
        run: RunId,
    },
    /// Say what landing this child run on its parent would do.
    PreviewLanding {
        run: RunId,
    },
    /// Land this child run on its parent, then close it (ADR 0009):
    /// one that works in several repositories lands in each at once
    /// (ADR 0076).
    Land {
        run: RunId,
    },
    /// Drop this child run: abandon its own changes and close it.
    DropChild {
        run: RunId,
    },
    /// Take this chat out of its parent's landing queue.
    Unqueue {
        run: RunId,
    },
    /// Start heiko's turn on this main chat again, to resolve what its
    /// last turn left in conflict.
    ResolveAgain {
        main: RunId,
    },
    /// The person will resolve this main chat's conflicts themselves:
    /// the card goes, and the mark stays until main is clean.
    DismissConflicts {
        main: RunId,
    },
    /// Run a query against the store.
    Query {
        sql: String,
    },
    /// Pair this phone with the heiko on a computer, or reach it again.
    /// Handled on the phone, never sent up.
    #[serde(skip)]
    Pair(PairRequest),
    /// Go on with a run heiko closing cut off, in its workspace, with
    /// heiko's message saying so. The host answers with a
    /// [`crate::update::HostUpdate::HeikoTurn`], or `resume_failed`.
    ResumeCutOff {
        run: RunId,
    },
    /// Fetch the forge's repository list again during setup.
    RefreshRepos,
    /// Clone these repositories (`owner/name`) into heiko's storage,
    /// each into the project `into` says.
    CloneRepos {
        repos: Vec<String>,
        into: AddTo,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<uuid::Uuid>,
    },
    /// The person reached the end of first-run setup, with these
    /// repositories picked: plugins' host halves hear it
    /// (`HostHalf::setup_finished`). Said once.
    SetupFinished {
        repos: Vec<heiko_ui_plugin::points::SetupRepo>,
    },
    /// Write a pull request draft from the run.
    PreparePullRequest {
        run: RunId,
    },
    /// Diff the code of a run and its fork.
    CompareCode {
        main: RunId,
        fork: RunId,
    },
    /// Push the run's branch(es) and open the pull request set (or ship
    /// local bookmarks).
    CreatePullRequest {
        run: RunId,
        title: String,
        body: String,
        draft: bool,
        keep_pushing: bool,
        reviewers: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sibling_edits: Vec<crate::pull_request::PrDraftEdit>,
    },
    /// Merge all open pull requests in `run`'s PR set on the forge (ADR 0077).
    MergePullRequest {
        run: RunId,
    },
    /// Exclude or re-include a top-level run from `project`'s workspace
    /// (ADR 0078 §2).
    SetRunWorkspaceExcluded {
        project: heiko_ui_plugin::ProjectId,
        run: RunId,
        excluded: bool,
    },
    /// Snapshot and refresh `project`'s workspace on route entry or focus
    /// (ADR 0078 §3).
    RefreshProjectWorkspace {
        project: heiko_ui_plugin::ProjectId,
    },
    /// Fold all local edits in `project`'s workspace into a new commit on
    /// `target_run` (or queue while `target_run` is mid-turn, ADR 0078 §4.2).
    MoveWorkspaceToRun {
        project: heiko_ui_plugin::ProjectId,
        target_run: RunId,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Cancel a queued `Move to run` patch before the target run's turn ends
    /// (ADR 0078 §4.2).
    CancelQueuedWorkspaceRoute {
        project: heiko_ui_plugin::ProjectId,
    },
    /// Extract local edits from `project`'s workspace into a new top-level run
    /// off `main` (ADR 0078 §4.3).
    StartRunFromWorkspace {
        project: heiko_ui_plugin::ProjectId,
        title: String,
        model: ModelChoice,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Fork `parent_run` with the local edits from `project`'s workspace when
    /// those edits depend on `parent_run` (ADR 0078 §4.3).
    ForkRunFromWorkspaceDependency {
        project: heiko_ui_plugin::ProjectId,
        parent_run: RunId,
        title: String,
        model: ModelChoice,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Dismiss the sibling-dependency prompt in `project`'s workspace
    /// (ADR 0078 §4.3).
    DismissWorkspaceDependency {
        project: heiko_ui_plugin::ProjectId,
    },
    /// Discard all uncommitted local edits above `project`'s workspace merge
    /// (ADR 0078 §6), bound to `expected` when confirmed from the UI.
    DiscardWorkspaceEdits {
        project: heiko_ui_plugin::ProjectId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<crate::project_workspace::WorkspaceDiscardScope>,
    },
    /// Fetch `origin` and rebase clean idle runs in `project`'s workspace onto
    /// the updated `main` (ADR 0078 §4.1).
    UpdateProjectFromMain {
        project: heiko_ui_plugin::ProjectId,
    },
    /// Rebase and resolve a `main`-conflicted run in `project` (ADR 0078 §4.1).
    RebaseConflictedWorkspaceRun {
        project: heiko_ui_plugin::ProjectId,
        run: RunId,
    },
    /// Resolve integration conflicts in `project`'s workspace with an agent
    /// (ADR 0078 §5).
    ResolveWorkspaceConflictsWithAgent {
        project: heiko_ui_plugin::ProjectId,
        model: ModelChoice,
    },
    /// Manually fold a resolved file (or an explicit markerless choice) into
    /// `project`'s integrated workspace commit `M` without an agent.
    ApplyManualWorkspaceResolution {
        project: heiko_ui_plugin::ProjectId,
        repo: String,
        path: String,
        choice: heiko_ui_plugin::vcs::ManualConflictChoice,
    },
    /// Load the full unified `FileDiff` for `(repo, path)` in `project`'s
    /// combined workspace diff against `main` (ADR 0078 §6).
    LoadProjectWorkspaceFileDiff {
        project: heiko_ui_plugin::ProjectId,
        repo: String,
        path: String,
        #[serde(default)]
        diff_key: (String, String),
    },
    /// Open a local terminal in `project`'s workspace directory (or a specific
    /// repository subdirectory, ADR 0078 §1).
    OpenProjectTerminal {
        project: heiko_ui_plugin::ProjectId,
        repo: Option<String>,
    },
    /// Open `project`'s workspace (and optional `(repo, path)` file) in the
    /// person's local editor (ADR 0078 §1).
    OpenProjectInEditor {
        project: heiko_ui_plugin::ProjectId,
        file: Option<(String, String)>,
    },
    /// Manually sync the live model catalogs across all signed-in providers,
    /// replacing cached catalogs on success and keeping the last cache offline.
    RefreshModels,
    /// Adds a Git or Jujutsu folder selected on the host computer.
    AddLocalRepo {
        request: String,
        folder: std::path::PathBuf,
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
    Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize,
)]
pub enum AddTo {
    /// A project of its own, under the repository's name.
    #[default]
    Own,
    /// A new project of this name, which the repositories added
    /// together share: the first is its home.
    New(String),
    /// A project there already.
    Project(heiko_ui_plugin::ProjectId),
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
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LandingState {
    /// Waiting for the host's preview.
    Previewing,
    /// What landing would do, or why it cannot.
    Preview(Result<Landing, String>),
    /// Landing now.
    Landing,
    /// Asking before dropping the child.
    ConfirmDrop,
    /// Dropping now.
    Dropping,
}

/// The repository and ownership checked when a window requested an operation.
/// Its request ID lets a window correlate one completion with one attempt.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RepoOperation {
    pub repository: heiko_ui_plugin::RepoId,
    pub owner: heiko_ui_plugin::ProjectId,
    pub request: uuid::Uuid,
}
