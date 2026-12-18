//! Toolkit-free workspace state, events, CRDT replica reducer, turn flows,
//! and [`headless::HeadlessWorkspace`].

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
pub mod replica;
pub mod synced;

pub use flow::RunFlows;
pub use replica::{RemoteApplied, ReplicaOutcome};
pub use synced::{AppliedEvent, AppliedUpdate, Replica, ReplicaRole, Synced};

/// Maximum number of cached branch-comparison diffs held in memory.
pub const MAX_BRANCH_CODE: usize = 16;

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

/// Generates [`WorkspaceEvent`] (all events, including desktop-only ones) and
/// [`PhoneEvent`] (only events a paired phone may send over CBOR), along with
/// lossless `From<PhoneEvent> for WorkspaceEvent` and
/// `TryFrom<WorkspaceEvent> for PhoneEvent` conversions from a single variant
/// list.
macro_rules! define_workspace_events {
    (
        phone { $($phone:tt)* }
        local { $($local:tt)* }
    ) => {
        define_workspace_events!(
            @munch
            ws: []
            phone: []
            from: []
            try_from: []
            rest: [ $($phone)* ]
            local: [ $($local)* ]
        );
    };
    (
        @munch
        ws: [ $($ws:tt)* ]
        phone: [ $($ph:tt)* ]
        from: [ $($from:tt)* ]
        try_from: [ $($try_from:tt)* ]
        rest: [
            $(#[$vmeta:meta])*
            $vtag:literal => $name:ident {
                $(
                    $(#[$fmeta:meta])*
                    $ftag:literal $([with = $cbor_with:literal])? => $fname:ident : $fty:ty
                ),* $(,)?
            } $(, $($rest:tt)*)?
        ]
        local: [ $($local:tt)* ]
    ) => {
        define_workspace_events!(
            @munch
            ws: [
                $($ws)*
                $(#[$vmeta])*
                $name {
                    $(
                        $(#[$fmeta])*
                        $fname: $fty,
                    )*
                },
            ]
            phone: [
                $($ph)*
                $(#[$vmeta])*
                #[n($vtag)]
                $name {
                    $(
                        $(#[$fmeta])*
                        #[cbor(n($ftag) $(, with = $cbor_with)?)]
                        $fname: $fty,
                    )*
                },
            ]
            from: [
                $($from)*
                PhoneEvent::$name { $($fname,)* } => WorkspaceEvent::$name { $($fname,)* },
            ]
            try_from: [
                $($try_from)*
                WorkspaceEvent::$name { $($fname,)* } => Ok(PhoneEvent::$name { $($fname,)* }),
            ]
            rest: [ $($($rest)*)? ]
            local: [ $($local)* ]
        );
    };
    (
        @munch
        ws: [ $($ws:tt)* ]
        phone: [ $($ph:tt)* ]
        from: [ $($from:tt)* ]
        try_from: [ $($try_from:tt)* ]
        rest: [
            $(#[$vmeta:meta])*
            $vtag:literal => $name:ident ( $ftag:literal => $fty:ty ) $(, $($rest:tt)*)?
        ]
        local: [ $($local:tt)* ]
    ) => {
        define_workspace_events!(
            @munch
            ws: [
                $($ws)*
                $(#[$vmeta])*
                $name($fty),
            ]
            phone: [
                $($ph)*
                $(#[$vmeta])*
                #[n($vtag)]
                $name(#[n($ftag)] $fty),
            ]
            from: [
                $($from)*
                PhoneEvent::$name(value) => WorkspaceEvent::$name(value),
            ]
            try_from: [
                $($try_from)*
                WorkspaceEvent::$name(value) => Ok(PhoneEvent::$name(value)),
            ]
            rest: [ $($($rest)*)? ]
            local: [ $($local)* ]
        );
    };
    (
        @munch
        ws: [ $($ws:tt)* ]
        phone: [ $($ph:tt)* ]
        from: [ $($from:tt)* ]
        try_from: [ $($try_from:tt)* ]
        rest: [
            $(#[$vmeta:meta])*
            $vtag:literal => $name:ident $(, $($rest:tt)*)?
        ]
        local: [ $($local:tt)* ]
    ) => {
        define_workspace_events!(
            @munch
            ws: [
                $($ws)*
                $(#[$vmeta])*
                $name,
            ]
            phone: [
                $($ph)*
                $(#[$vmeta])*
                #[n($vtag)]
                $name,
            ]
            from: [
                $($from)*
                PhoneEvent::$name => WorkspaceEvent::$name,
            ]
            try_from: [
                $($try_from)*
                WorkspaceEvent::$name => Ok(PhoneEvent::$name),
            ]
            rest: [ $($($rest)*)? ]
            local: [ $($local)* ]
        );
    };
    (
        @munch
        ws: [ $($ws:tt)* ]
        phone: [ $($ph:tt)* ]
        from: [ $($from:tt)* ]
        try_from: [ $($try_from:tt)* ]
        rest: []
        local: [ $($local:tt)* ]
    ) => {
        /// What the user asked for. The host subscribes and acts on these.
        #[derive(
            Debug,
            Clone,
            PartialEq,
            serde::Serialize,
            serde::Deserialize,
        )]
        pub enum WorkspaceEvent {
            $($ws)*
            $($local)*
        }

        /// The subset of [`WorkspaceEvent`]s that a paired phone may send to
        /// the host over the wire. Desktop-only events (`OpenProjects`,
        /// `Pair`, `OpenProjectTerminal`, `OpenProjectInEditor`,
        /// `AddLocalRepo`) are absent at compile time so they can neither be
        /// constructed nor CBOR-decoded on the phone boundary.
        #[derive(
            Debug,
            Clone,
            PartialEq,
            serde::Serialize,
            serde::Deserialize,
            minicbor::Encode,
            minicbor::Decode,
        )]
        pub enum PhoneEvent {
            $($ph)*
        }

        impl From<PhoneEvent> for WorkspaceEvent {
            fn from(event: PhoneEvent) -> Self {
                match event {
                    $($from)*
                }
            }
        }

        impl TryFrom<WorkspaceEvent> for PhoneEvent {
            type Error = WorkspaceEvent;

            fn try_from(event: WorkspaceEvent) -> Result<Self, Self::Error> {
                match event {
                    $($try_from)*
                    other => Err(other),
                }
            }
        }
    };
}

define_workspace_events! {
    phone {
        /// A plugin's UI state changed here: the host keeps it, and every
        /// interface shows it (ADR 0045).
        0 => Ui {
            0 => event: heiko_ui_plugin::UiEvent,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => class_a: Option<ClassAStamp>,
        },
        /// Remote peer's full Class A CRDT state received for heartbeat
        /// anti-entropy reconciliation (ADR 0072).
        1 => SyncClassA(0 => Box<ClassAState>),
        /// Start a new run with this prompt, on this model, in `project`
        /// (ADR 0076).
        2 => NewRun {
            0 => prompt: String,
            1 => model: ModelChoice,
            2 => project: heiko_ui_plugin::ProjectId,
            /// Images that go with the prompt.
            #[serde(default)]
            3 => images: Vec<heiko_ai::message::ImageContent>,
            /// The id of the issue the run works on (ADR 0075); none starts
            /// it on none.
            #[serde(default)]
            4 => issue: Option<String>,
            /// The asking interface's launch ([`crate::launch::Launch`]),
            /// which the host echoes on the run it starts
            /// ([`crate::view::RunView::fork_request`]). The same request
            /// sent again starts no second run.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            5 => request: Option<String>,
        },
        /// Stop listing the project. Its runs and its repositories'
        /// checkouts stay.
        4 => HideProject {
            0 => project: heiko_ui_plugin::ProjectId,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => class_a: Option<ClassAStamp>,
        },
        /// Create a new project with 0 repositories (ADR 0076).
        5 => CreateProject {
            0 => name: String,
            /// Window-local operation that receives a correlated outcome.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => request: Option<String>,
        },
        /// Give the project another name. Its id stays.
        6 => RenameProject {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => name: String,
        },
        /// Remove the repository from its project, which keeps another. Its
        /// runs and checkout stay.
        7 => RemoveRepo {
            0 => repo: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => scope: Option<RepoOperation>,
        },
        /// Move the repository into another project: it leaves the one it
        /// was in, which goes with its last repository.
        8 => MoveRepo {
            0 => repo: String,
            1 => project: heiko_ui_plugin::ProjectId,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            2 => scope: Option<RepoOperation>,
        },
        /// Bring new commits into the repository from its source.
        9 => UpdateRepo {
            0 => repo: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => scope: Option<RepoOperation>,
        },
        /// A plugin's UI asks its host half to carry out `action`.
        10 => PluginAct {
            0 => plugin: String,
            1 [with = "heiko_cbor_json"] => action: serde_json::Value,
            /// The phone's call that asked, if one did (ADR 0046).
            2 => asker: Option<u64>,
            /// The native setup contribution that may receive this action's reply.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            3 => setup_scope: Option<String>,
            /// An interface waiting for the action to finish, even without a reply.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            4 => request: Option<String>,
        },
        /// A phone's click, command or key for a plugin, which the computer
        /// carries out where the phone drew it (ADR 0046).
        11 => PluginCall {
            0 => id: u64,
            1 => plugin: String,
            2 => origin: crate::plugins::Origin,
            3 => layout: heiko_ui_plugin::wire::Layout,
            4 => call: crate::plugins::PluginCall,
        },
        /// A phone asks the computer for the plugins' views it drew without
        /// (ADR 0046).
        12 => AskViews(0 => Vec<heiko_ui_plugin::wire::ViewKey>),
        /// A phone no longer draws these views (ADR 0046).
        13 => DropViews(0 => Vec<heiko_ui_plugin::wire::ViewKey>),
        /// A tree's image asks its plugin's host half for the picture `key`
        /// with `action` (ADR 0045).
        14 => PluginFetch {
            0 => plugin: String,
            1 => key: String,
            2 [with = "heiko_cbor_json"] => action: serde_json::Value,
        },
        /// Save a plugin's settings: everywhere, or as `project`'s own copy.
        /// No settings drops the project's copy (ADR 0029).
        15 => PluginSettings {
            0 => plugin: String,
            1 => project: Option<String>,
            2 [with = "heiko_cbor_json::option"] => settings: Option<serde_json::Value>,
        },
        /// Store `body` as `plugin`'s record with `run`; every interface
        /// folds it once stored.
        16 => PluginRecord {
            0 => run: RunId,
            1 => plugin: String,
            2 [with = "heiko_cbor_json"] => body: serde_json::Value,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            3 => class_a: Option<ClassAStamp>,
        },
        /// Close the conversation: it leaves the sidebar (History keeps it),
        /// and stops if it is going. A message to it opens it again.
        17 => CloseRun {
            0 => run: RunId,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => class_a: Option<ClassAStamp>,
        },
        /// The person's message to a run. The host decides what it does,
        /// as the run is when it arrives: a run that is going reads it
        /// before its next turn (`Run::steer`); a finished one goes on with
        /// it, on `model`.
        18 => Say {
            0 => run: RunId,
            1 => text: String,
            /// Correlates delivery with the interface that sent this message.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            2 => request: Option<String>,
            3 => model: ModelChoice,
            /// Images that go with the text.
            #[serde(default)]
            4 => images: Vec<heiko_ai::message::ImageContent>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            5 => class_a: Option<ClassAStamp>,
        },
        /// The bytes of an image the person sent `run`, which an interface
        /// draws. The host answers with [`crate::update::HostUpdate::Picture`].
        19 => Picture {
            0 => run: RunId,
            1 => picture: crate::view::Picture,
        },
        20 => Cancel {
            0 => run: RunId,
        },
        /// Fork the run after `turn` (its latest turn when `None`): a new
        /// run on `prompt`, from that turn's conversation and code.
        21 => Fork {
            0 => run: RunId,
            1 => turn: Option<u32>,
            /// Identifies the requesting interface's fork, if it wants to open it.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            2 => request: Option<String>,
            3 => prompt: String,
            4 => model: ModelChoice,
            /// Images that go with the prompt.
            #[serde(default)]
            5 => images: Vec<heiko_ai::message::ImageContent>,
        },
        /// Make `choice` `agent`'s model when a run does not pick one.
        22 => SetDefaultModel {
            0 => agent: String,
            1 => choice: ModelChoice,
            /// If selected from the live Models page, require this provider at dispatch.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            2 => catalog_provider: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            3 => class_a: Option<ClassAStamp>,
        },
        /// Leave the model out of the picker, or show it again.
        23 => HideModel {
            0 => id: String,
            1 => hidden: bool,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            2 => class_a: Option<ClassAStamp>,
        },
        /// Keep this branch of a fork and drop the others.
        24 => KeepBranch {
            0 => run: RunId,
        },
        /// Say what landing this child run on its parent would do.
        25 => PreviewLanding {
            0 => run: RunId,
        },
        /// Land this child run on its parent, then close it (ADR 0009):
        /// one that works in several repositories lands in each at once
        /// (ADR 0076).
        26 => Land {
            0 => run: RunId,
        },
        /// Drop this child run: abandon its own changes and close it.
        27 => DropChild {
            0 => run: RunId,
        },
        /// Take this chat out of its parent's landing queue.
        28 => Unqueue {
            0 => run: RunId,
        },
        /// Start heiko's turn on this main chat again, to resolve what its
        /// last turn left in conflict.
        29 => ResolveAgain {
            0 => main: RunId,
        },
        /// The person will resolve this main chat's conflicts themselves:
        /// the card goes, and the mark stays until main is clean.
        30 => DismissConflicts {
            0 => main: RunId,
        },
        /// Run a query against the store.
        31 => Query {
            0 => sql: String,
        },
        /// Go on with a run heiko closing cut off, in its workspace, with
        /// heiko's message saying so. The host answers with a
        /// [`crate::update::HostUpdate::HeikoTurn`], or `resume_failed`.
        33 => ResumeCutOff {
            0 => run: RunId,
        },
        /// Fetch the forge's repository list again during setup.
        34 => RefreshRepos,
        /// Clone these repositories (`owner/name`) into heiko's storage,
        /// each into the project `into` says.
        35 => CloneRepos {
            0 => repos: Vec<String>,
            1 => into: AddTo,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            2 [with = "crate::setup::cbor_opt_uuid"] => request: Option<uuid::Uuid>,
        },
        /// The person reached the end of first-run setup, with these
        /// repositories picked: plugins' host halves hear it
        /// (`HostHalf::setup_finished`). Said once.
        36 => SetupFinished {
            0 => repos: Vec<heiko_ui_plugin::points::SetupRepo>,
        },
        /// Write a pull request draft from the run.
        37 => PreparePullRequest {
            0 => run: RunId,
        },
        /// Diff the code of a run and its fork.
        38 => CompareCode {
            0 => main: RunId,
            1 => fork: RunId,
        },
        /// Push the run's branch(es) and open the pull request set (or ship
        /// local bookmarks).
        39 => CreatePullRequest {
            0 => run: RunId,
            1 => title: String,
            2 => body: String,
            3 => draft: bool,
            4 => keep_pushing: bool,
            5 => reviewers: Vec<String>,
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            6 => sibling_edits: Vec<crate::pull_request::PrDraftEdit>,
        },
        /// Merge all open pull requests in `run`'s PR set on the forge (ADR 0077).
        40 => MergePullRequest {
            0 => run: RunId,
        },
        /// Exclude or re-include a top-level run from `project`'s workspace
        /// (ADR 0078 §2).
        41 => SetRunWorkspaceExcluded {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => run: RunId,
            2 => excluded: bool,
        },
        /// Snapshot and refresh `project`'s workspace on route entry or focus
        /// (ADR 0078 §3).
        42 => RefreshProjectWorkspace {
            0 => project: heiko_ui_plugin::ProjectId,
        },
        /// Fold all local edits in `project`'s workspace into a new commit on
        /// `target_run` (or queue while `target_run` is mid-turn, ADR 0078 §4.2).
        43 => MoveWorkspaceToRun {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => target_run: RunId,
            2 => title: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            3 => request: Option<String>,
        },
        /// Cancel a queued `Move to run` patch before the target run's turn ends
        /// (ADR 0078 §4.2).
        44 => CancelQueuedWorkspaceRoute {
            0 => project: heiko_ui_plugin::ProjectId,
        },
        /// Extract local edits from `project`'s workspace into a new top-level run
        /// off `main` (ADR 0078 §4.3).
        45 => StartRunFromWorkspace {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => title: String,
            2 => model: ModelChoice,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            3 => request: Option<String>,
        },
        /// Fork `parent_run` with the local edits from `project`'s workspace when
        /// those edits depend on `parent_run` (ADR 0078 §4.3).
        46 => ForkRunFromWorkspaceDependency {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => parent_run: RunId,
            2 => title: String,
            3 => model: ModelChoice,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            4 => request: Option<String>,
        },
        /// Dismiss the sibling-dependency prompt in `project`'s workspace
        /// (ADR 0078 §4.3).
        47 => DismissWorkspaceDependency {
            0 => project: heiko_ui_plugin::ProjectId,
        },
        /// Discard all uncommitted local edits above `project`'s workspace merge
        /// (ADR 0078 §6), bound to `expected` when confirmed from the UI.
        48 => DiscardWorkspaceEdits {
            0 => project: heiko_ui_plugin::ProjectId,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => expected: Option<crate::project_workspace::WorkspaceDiscardScope>,
        },
        /// Fetch `origin` and rebase clean idle runs in `project`'s workspace onto
        /// the updated `main` (ADR 0078 §4.1).
        49 => UpdateProjectFromMain {
            0 => project: heiko_ui_plugin::ProjectId,
        },
        /// Rebase and resolve a `main`-conflicted run in `project` (ADR 0078 §4.1).
        50 => RebaseConflictedWorkspaceRun {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => run: RunId,
        },
        /// Resolve integration conflicts in `project`'s workspace with an agent
        /// (ADR 0078 §5).
        51 => ResolveWorkspaceConflictsWithAgent {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => model: ModelChoice,
        },
        /// Manually fold a resolved file (or an explicit markerless choice) into
        /// `project`'s integrated workspace commit `M` without an agent.
        52 => ApplyManualWorkspaceResolution {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => repo: String,
            2 => path: String,
            3 => choice: heiko_ui_plugin::vcs::ManualConflictChoice,
        },
        /// Load the full unified `FileDiff` for `(repo, path)` in `project`'s
        /// combined workspace diff against `main` (ADR 0078 §6).
        53 => LoadProjectWorkspaceFileDiff {
            0 => project: heiko_ui_plugin::ProjectId,
            1 => repo: String,
            2 => path: String,
            #[serde(default)]
            3 => diff_key: (String, String),
        },
        /// Manually sync the live model catalogs across all signed-in providers,
        /// replacing cached catalogs on success and keeping the last cache offline.
        56 => RefreshModels,
        /// Set the app-level model for background tasks and `uses.infer` plugins.
        58 => SetAppModel {
            0 => choice: crate::models::AppModel,
        },
        /// Set a per-plugin model override for a `uses.infer` plugin.
        59 => SetPluginModel {
            0 => plugin: String,
            1 => choice: crate::models::PluginModelChoice,
        },
        /// Patch or unset keys in a unified settings namespace (global or per-project).
        60 => PatchSetting {
            0 => namespace: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            1 => project: Option<String>,
            2 => patch: heiko_ui_plugin::PluginValue,
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            3 => unset: Vec<String>,
        },
    }
    local {
        /// The projects the sidebar shows open, to open them the same way
        /// next time.
        OpenProjects(Vec<heiko_ui_plugin::ProjectId>),
        /// Pair this phone with the heiko on a computer, or reach it again.
        /// Handled on the phone, never sent up.
        #[serde(skip)]
        Pair(PairRequest),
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
        /// Adds a Git or Jujutsu folder selected on the host computer.
        AddLocalRepo {
            request: String,
            folder: std::path::PathBuf,
            project: heiko_ui_plugin::ProjectId,
        },
    }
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
