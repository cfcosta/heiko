//! The window's root view: the runs, the screen on show and the way
//! back, and the layout for the window's width.
//!
//! The workspace never talks to an agent. Runs come in through
//! [`Workspace::apply_streamed`] on the computer that runs them,
//! [`Workspace::apply_event`] and [`Workspace::update_run`], the rest of
//! what it shows through [`Catalog`]; what the user asks for goes out as a
//! [`WorkspaceEvent`], for the host to carry out.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};

use gpui::{
    AnyElement,
    App,
    Context,
    Entity,
    EventEmitter,
    FocusHandle,
    Focusable,
    ListAlignment,
    ListOffset,
    ListState,
    Subscription,
    Task,
    Window,
    actions,
    div,
    prelude::*,
    px,
};
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_ui_plugin::vcs::Landing;

use crate::{
    assets::Icon,
    catalog::Catalog,
    input::{InputEvent, TextInput},
    models::ModelChoice,
    pairing::{PairRequest, PairStep, Pairing, PairingUpdate, Progress},
    pull_request::{PrState, PullRequest},
    push::PushState,
    route::{self, Route},
    setup::{CloneState, RepoClone, Setup, SetupStep, SetupUpdate, Stage},
    theme::{
        Design as _,
        IconSize,
        NARROW_MAX,
        PHONE_MAX,
        Theme,
        Type,
        size,
        sp,
        theme,
    },
    ui::{
        self,
        chrome,
        components::ButtonKind,
        inspector,
        screens,
        transcript,
    },
    update::HostUpdate,
    view::{
        ChildKind,
        CodeState,
        Ending,
        Item,
        LandedCard,
        LandingRecord,
        Origin,
        RunStatus,
        RunView,
    },
};

actions!(
    workspace,
    [
        GoBack,
        NewRun,
        ShowRuns,
        ShowHistory,
        ShowPlugins,
        Search,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        SlashUp,
        SlashDown,
        SlashComplete,
        OpenItem
    ]
);

mod cards;
mod composer;
pub(crate) mod events;
mod fork;
pub mod issues;
mod keys;
mod landing;
mod layout;
mod navigation;
mod onboarding;
mod pairing;
mod pull_request;
mod push;
mod reasoning;
mod submit;
mod synced;

use keys::CONTEXT;
pub use keys::{
    ResolvedPluginKey,
    bind_keys,
    reserved_keystrokes,
    resolve_plugin_keys,
};
pub use synced::Synced;

/// Causal Class A metadata carried directly on a Class A [`WorkspaceEvent`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClassAStamp {
    pub stamp: heiko_crdt::dot::Hlc,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<Box<crate::class_a::ClassAState>>,
}

impl ClassAStamp {
    pub fn new(
        stamp: heiko_crdt::dot::Hlc,
        delta: Option<crate::class_a::ClassAState>,
    ) -> Self {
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
    SyncClassA(Box<crate::class_a::ClassAState>),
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
    },
    /// Move the repository into another project: it leaves the one it
    /// was in, which goes with its last repository.
    MoveRepo {
        repo: String,
        project: heiko_ui_plugin::ProjectId,
    },
    /// Bring new commits into the repository from its source.
    UpdateRepo {
        repo: String,
    },
    /// A plugin's UI asks its host half to carry out `action`.
    PluginAct {
        plugin: String,
        action: serde_json::Value,
        /// The phone's call that asked, if one did (ADR 0046).
        asker: Option<u64>,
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
        model: ModelChoice,
        /// Images that go with the text.
        #[serde(default)]
        images: Vec<heiko_ai::message::ImageContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_a: Option<ClassAStamp>,
    },
    /// The bytes of an image the person sent `run`, which an interface
    /// draws ([`crate::pictures`]). The host answers with
    /// [`HostUpdate::Picture`].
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
    /// one that works in several repositories lands in each, through
    /// that repository's own queue (ADR 0075).
    Land {
        run: RunId,
    },
    /// Land this run in `repo`, one of the repositories it works in,
    /// with the conflicting files the person saw there confirmed.
    LandIn {
        run: RunId,
        repo: heiko_ui_plugin::RepoId,
        #[serde(default)]
        confirmed: Vec<String>,
    },
    /// Drop this child run: abandon its own changes and close it.
    DropChild {
        run: RunId,
    },
    /// Take this chat out of its main chat's landing queue.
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
    /// Pair this phone with the heiko on a computer, or reach it again;
    /// answer with [`Workspace::update_pairing`].
    /// Handled on the phone, never sent up.
    #[serde(skip)]
    Pair(PairRequest),
    /// Go on with a run heiko closing cut off, in its workspace, with
    /// heiko's message saying so. The host answers with a
    /// [`HostUpdate::HeikoTurn`], or [`Workspace::resume_failed`].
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
    },
    /// The person reached the end of first-run setup, with these
    /// repositories picked: plugins' host halves hear it
    /// (`HostHalf::setup_finished`). Said once.
    SetupFinished {
        repos: Vec<heiko_ui_plugin::points::SetupRepo>,
    },
    /// Write a pull request draft from the run, for
    /// [`Workspace::set_pull_request`].
    PreparePullRequest {
        run: RunId,
    },
    /// Diff the code of a run and its fork, for
    /// [`Workspace::set_branch_code`].
    CompareCode {
        main: RunId,
        fork: RunId,
    },
    /// Push the repository's trunk, the main chat's commits, to the
    /// forge (ADR 0023); fetch first when `fetch`, which puts them on top
    /// of the forge's new commits. Answer with [`HostUpdate::Pushed`].
    Push {
        repo: String,
        fetch: bool,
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
}

/// The project a repository being added goes into.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize,
)]
pub enum AddTo {
    /// A project of its own, under the repository's name: what first-run
    /// setup makes of each repository picked.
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
    /// Clone repositories from where they are hosted, into the project
    /// [`Workspace::adding_to`] says.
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

/// What the composer says while its message starts a run.
const NEW_RUN_PLACEHOLDER: &str =
    "Describe a change, paste an issue, or @ a file";

/// How long a plugin's note stays over the composer.
const COMPOSER_NOTE_FOR: Duration = Duration::from_secs(4);

/// How far the system's bars reach into the window, in pixels: a
/// phone's status bar from the top, its navigation bar from the bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SystemBars {
    pub top: f32,
    pub bottom: f32,
}

pub struct Workspace {
    pub(crate) name: String,
    pub(crate) runs: Vec<RunView>,
    pub(crate) catalog: Catalog,
    pub(crate) route: Route,
    pub(crate) back_stack: Vec<Route>,
    /// The run the composer and the inspector act on.
    current: Option<RunId>,
    pub(crate) composer: Entity<TextInput>,
    pub(crate) history_filter: Entity<TextInput>,
    /// History's query box, and what the last query returned.
    pub(crate) query: Entity<TextInput>,
    pub(crate) query_result: Option<Result<heiko_store::Table, String>>,
    /// Every plugin's UI state, alike on every interface (ADR 0045).
    pub(crate) ui_state: heiko_ui_plugin::UiState,
    /// Class A causal delta-CRDT replica state (ADR 0072 Phase 3).
    pub(crate) crdt: crate::class_a::ClassAState,
    /// Monotonic HLC generator for this device's replica.
    pub(crate) hlc: heiko_crdt::dot::HlcClock,
    /// Optional wall-clock override (nanoseconds since UNIX epoch) used by
    /// tests simulating backwards clock jumps; defaults to [`crate::class_a::now_nanos`].
    pub(crate) clock: Option<std::rc::Rc<dyn Fn() -> u64>>,
    /// The editors of plugins' tree inputs in this window.
    pub(crate) tree_inputs:
        std::rc::Rc<std::cell::RefCell<crate::tree_inputs::TreeInputs>>,
    /// The views of plugins' tree widgets in this window.
    pub(crate) tree_widgets:
        std::rc::Rc<std::cell::RefCell<crate::tree_widgets::TreeWidgets>>,
    /// Files attached to the next message.
    pub(crate) attachments: Vec<crate::attach::Attachment>,
    /// The search palette, and what is typed in it.
    pub(crate) searching: bool,
    pub(crate) search: Entity<TextInput>,
    /// Whether the side panel shows the event log open.
    events_open: bool,
    sheet_open: bool,
    /// Steering messages the host took that the run has not read yet,
    /// in order, per run.
    queued: HashMap<RunId, Vec<String>>,
    /// Finished runs asked to go on, with how they had ended, until they
    /// start again.
    resuming: HashMap<RunId, RunStatus>,
    /// How many of each run's replies the user has seen: the rest are
    /// unread.
    seen: HashMap<RunId, usize>,
    /// Conversations closed: not in the sidebar.
    pub(crate) closed: HashSet<RunId>,
    /// The run row under the pointer, which offers to close it.
    pub(crate) hovered_run: Option<RunId>,
    /// The composer is writing a fork of this run, after this turn.
    pub(crate) forking: Option<(RunId, u32)>,
    /// A dialog over the app: something failed.
    pub(crate) dialog: Option<Dialog>,
    /// The model the next run starts on, and whether the user picked it
    /// (else it follows coder's default).
    pub(crate) next_model: ModelChoice,
    pub(crate) next_model_picked: bool,
    /// The model the fork being written runs on.
    pub(crate) fork_model: ModelChoice,
    /// Where the open model picker writes its choice.
    pub(crate) picker: Option<PickerTarget>,
    pub(crate) model_search: Entity<TextInput>,
    /// Whether the title bar explains the open run's fixed model.
    /// The model each open conversation's next message goes to, when
    /// someone picked one other than its current model.
    pub(crate) run_models: HashMap<RunId, ModelChoice>,
    /// Whether the last layout showed the inspector, for placing the
    /// model picker beside it.
    inspector_shown: bool,
    /// Whether the person opened the run's details: the inspector,
    /// beside the transcript. Closed, the transcript has the width.
    pub(crate) details_open: bool,
    /// Whether an issue's panel shows its second view, the rest of the
    /// open run, in place of what the board shows.
    panel_details: bool,
    /// The person's images this window has drawn, or asked the host for,
    /// by key ([`crate::pictures`]).
    pub(crate) pictures:
        std::cell::RefCell<HashMap<String, crate::pictures::Shown>>,
    /// Content-addressed BLAKE3 disk blob cache for verified offline images
    /// (`blobs/<blake3_hex>`, ADR 0072 §5).
    pub(crate) blob_cache: Option<crate::blobs::BlobCache>,
    /// Runs whose pane ([`heiko_ui_plugin::points::PANE`]) is open.
    pane_open: HashSet<RunId>,
    /// How fresh each run's pane was when last drawn: it opens once it
    /// grew since.
    pane_seen: HashMap<RunId, u64>,
    /// The title of the current run's pane, when a plugin draws one; set
    /// as the workspace draws.
    pub(crate) pane_title: Option<String>,
    /// How large the interface is drawn: 1 is as designed. Every size
    /// is in rems, so this sets the rem.
    pub(crate) zoom: f32,
    /// Where the interface's settings are saved; none keeps the zoom
    /// for this window only.
    interface_settings: Option<std::path::PathBuf>,
    /// The project History shows the runs of; none shows all.
    pub(crate) history_project: Option<heiko_ui_plugin::ProjectId>,
    /// Monotonic counter bumped whenever the structural shape of `runs` or
    /// `closed` changes (run added/removed/started/ended/closed/turn-changed),
    /// letting observers like `forecast::follow` skip work on streaming tokens
    /// and unrelated UI repaints.
    runs_shape_version: u64,
    /// Plugin notes opened to show their detail, as `(run, item index)`.
    /// Notes start closed.
    pub(crate) open_notes: HashSet<(RunId, usize)>,
    /// Tool cards that fold, opened, by run and call id. They start closed.
    open_cards: HashMap<RunId, HashSet<String>>,
    /// The calls whose body the person asked to see all of: past its
    /// peek, `+ N more` clicked.
    whole_cards: HashMap<RunId, HashSet<String>>,
    /// Stretches of calls the person folded or opened, by their run and
    /// first call's id: whether each is folded (ADR 0060).
    stretch_folds: HashMap<RunId, HashMap<String, bool>>,
    pub(crate) kept_branch: Option<RunId>,
    /// Child runs on their way to landing, by run.
    landings: HashMap<RunId, LandingState>,
    /// The repositories each run is landing in now, when it works in
    /// several: asked for here, and not answered yet.
    repo_landings: HashSet<(RunId, heiko_ui_plugin::RepoId)>,
    /// Where each repository's push stands, by repository.
    pushes: HashMap<String, PushState>,
    /// Runs that proposed their landing with `vcs_land` in the turns
    /// since they last ended, and have not
    /// stopped yet.
    proposed: HashSet<RunId>,
    pub(crate) setup: Setup,
    pub(crate) pairing: Pairing,
    /// A computer's address and pairing code, typed.
    pub(crate) pair_address: Entity<TextInput>,
    pub(crate) pair_code: Entity<TextInput>,
    /// This phone's name, as the computer lists it.
    pub(crate) phone_name: Entity<TextInput>,
    pub(crate) pull_requests: HashMap<RunId, PullRequest>,
    /// The code of each comparison opened, by (run, fork).
    pub(crate) branch_code: HashMap<(RunId, RunId), CodeState>,
    /// What a run that stopped on the ChatGPT plan asks of the user.
    pub(crate) plan_alert: Option<heiko_ui_plugin::provider::Stopped>,
    pub(crate) repo_filter: Entity<TextInput>,
    /// The repository picker shows every match, not only the first
    /// [`crate::setup::SHOWN_REPOS`].
    pub(crate) repos_expanded: bool,
    pub(crate) first_task: Entity<TextInput>,
    pub(crate) pr_title: Entity<TextInput>,
    pub(crate) reviewers: Entity<TextInput>,
    pub(crate) github_issue_ref: Entity<TextInput>,
    /// The project the switcher has selected, whose tree the sidebar
    /// shows and whose repositories new runs start in: the one last
    /// chosen, or the last screen's.
    pub(crate) project: Option<heiko_ui_plugin::ProjectId>,
    /// The issue the new run's sentence names, one of the open
    /// project's; none starts the run on none.
    pub(crate) new_run_issue: Option<String>,
    /// Whether the new run's sentence shows the issues to pick up under
    /// its word for one.
    pub(crate) issue_word_open: bool,
    /// The projects a phone's list shows open.
    pub(crate) open_projects: HashSet<heiko_ui_plugin::ProjectId>,
    /// Projects that list all their runs, not only the newest.
    pub(crate) all_runs: HashSet<heiko_ui_plugin::ProjectId>,
    /// Whether the switcher's menu is open: every project, then New
    /// project.
    pub(crate) switcher_open: bool,
    /// The repository whose row menu is open on the Repositories
    /// screen.
    pub(crate) repo_row_menu: Option<String>,
    /// The project the repositories being added go into.
    pub(crate) adding_to: AddTo,
    /// The name of the project being made, typed.
    pub(crate) project_name: Entity<TextInput>,
    /// Runs whose forks and sub-agents the sidebar folds away.
    pub(crate) folded: HashSet<RunId>,
    /// The project whose menu is open.
    pub(crate) project_menu: Option<heiko_ui_plugin::ProjectId>,
    /// The inbox's selected row, from 0: where the selection stays
    /// when its item leaves the list.
    /// The keys were taken from the composer while a screen drew none:
    /// it has them back once it is drawn again.
    composer_unseen: bool,
    pub(crate) inbox_at: std::cell::Cell<usize>,
    /// What waits in each project, as worked out for the frame being
    /// drawn: a frame asks for it many times, and nothing changes
    /// while it draws. None between frames.
    pub(crate) inbox_frame: std::cell::RefCell<
        Option<HashMap<heiko_ui_plugin::ProjectId, Vec<crate::inbox::Item>>>,
    >,
    /// What the person answered in the inbox here, until each item
    /// leaves Waiting and Done says how ([`crate::inbox`]).
    pub(crate) answers: Vec<(
        heiko_ui_plugin::ProjectId,
        crate::inbox::Item,
        crate::inbox::Answer,
    )>,
    /// Why an onboarding step was opened from the app, if it was: once
    /// that is done, go back rather than on through onboarding.
    pub(crate) setup_goal: Option<SetupGoal>,
    /// Whether the person reached the end of first-run setup in this
    /// window: the host heard it once (`WorkspaceEvent::SetupFinished`).
    pub(crate) setup_finished: bool,
    /// What onboarding showed last frame, for its transitions.
    pub(crate) setup_motion: crate::motion::SetupMotion,
    /// The user asked for less motion: no loops, and plain fades.
    reduce_motion: bool,
    /// The composer popover's selected row, the text it was dismissed
    /// for (Esc), and the text it last saw.
    pub(crate) slash_selected: usize,
    pub(crate) slash_dismissed: Option<String>,
    pub(crate) slash_seen: String,
    /// The text last loaded into or read from `composer` for the active
    /// collaborative draft key, preventing echo loops on remote CRDT merges.
    pub(crate) composer_draft_shown: String,
    /// The collaborative draft key currently loaded in `composer`.
    pub(crate) composer_draft_key_loaded: Option<String>,
    /// The open run's transcript: only the items in view are laid out.
    /// While `follow` holds, it is kept scrolled to the newest item.
    transcript: ListState,
    /// The run and item count `transcript` was last told about.
    listed: Option<(RunId, usize)>,
    /// Keep the transcript at its bottom as the run grows. Scrolling up
    /// turns it off; scrolling back down turns it on.
    follow: bool,
    focus: FocusHandle,
    /// Scripted runs playing, for demos. Several can play at once; each
    /// removes itself on completion.
    replays: HashMap<u64, Task<()>>,
    next_replay: u64,
    /// When each run asked its model, until the model answers: its
    /// reasoning row counts the seconds from here. This device's own;
    /// the computer that runs the model also times its reasoning by it
    /// ([`Workspace::apply_streamed`]).
    pub(crate) asked: HashMap<RunId, Instant>,
    /// Whether a redraw comes once a second, as it does while a run
    /// waits on its model, so the reasoning row's seconds move.
    ticking: bool,
    /// Draw the phone layout in a phone-sized frame, whatever the width.
    phone_preview: bool,
    /// How far the phone board's row of columns is scrolled, and the
    /// column it last brought into view: a column opened is scrolled
    /// to once, and the person scrolls the row freely after.
    pub(crate) column_tabs: gpui::ScrollHandle,
    pub(crate) revealed_column: std::cell::Cell<Option<usize>>,
    /// Echo what the host applies, for phones.
    pub(crate) mirrored: bool,
    /// Lay out at exactly this size, pinned to the top left: for
    /// comparing screens against their designs.
    frame: Option<(f32, f32)>,
    /// How far the system's bars reach into the window, read at each
    /// frame: on a phone drawn edge to edge, its status bar and its
    /// navigation bar.
    system_bars: Option<std::rc::Rc<dyn Fn() -> SystemBars>>,
    /// The window's width at the last frame, for screens that size
    /// their columns to it.
    pub(crate) width: gpui::Pixels,
    /// The window's height at the last frame, where a plugin's modal
    /// lays its backdrop.
    pub(crate) height: gpui::Pixels,
    /// Where the app's screen starts in the window at the last frame:
    /// below the system's bar on a phone, and the phone's own corner in
    /// the phone preview, where a plugin's modal lays its backdrop.
    pub(crate) origin: (f32, f32),
    _subscriptions: Vec<Subscription>,
    /// The workspace itself, for plugins' handles.
    pub(crate) weak: gpui::WeakEntity<Workspace>,
    /// What plugins' handles asked, to carry out after the event.
    pub(crate) plugin_requests: crate::plugins::Requests,
    /// On a phone, the plugins' views the computer built (ADR 0046).
    pub(crate) remote_views:
        Option<std::cell::RefCell<crate::views::ViewCache>>,
    /// On a phone, the recent calls it sent the computer (bounded FIFO,
    /// ADR 0046) so multi-step sync + async `PluginReply` callbacks all
    /// match without leaking unboundedly.
    pub(crate) calls: std::collections::VecDeque<u64>,
    /// On the computer, the phone's call being carried out, which what
    /// it asks of a host half answers.
    pub(crate) asker: Option<u64>,
    /// On the computer, each view a phone asked for, as last built, and
    /// the phones that draw it.
    pub(crate) phone_views:
        BTreeMap<heiko_ui_plugin::wire::ViewKey, crate::views::Asked>,
    /// What a plugin asked to give the keys to, as the window draws.
    pub(crate) plugin_focus: Option<gpui::FocusHandle>,
    /// A plugin's note over the composer, and the task that takes it
    /// away again (`Request::Note`).
    pub(crate) composer_note: Option<(gpui::SharedString, Task<()>)>,
    /// The Plugins screen: what is selected, its tab, and the scope its
    /// settings show (ADR 0029).
    pub(crate) plugins_screen: crate::ui::screens::plugins::Selection,
    /// The plugin whose settings the inspector shows in place, and
    /// whether it shows them everywhere rather than in the run's
    /// repository.
    pub(crate) inspector_plugin: Option<String>,
    pub(crate) inspector_everywhere: bool,
    /// Whether a plugin drew in the composer's place last frame, and
    /// whether the composer takes the keys back now that none does.
    composer_replaced: std::cell::Cell<bool>,
    composer_back: std::cell::Cell<bool>,
    /// Live resolved plugin keybindings (static `Manifest::key` plus
    /// dynamic `Manifest::listed_keys`), updated on every catalog update.
    plugin_keys: Vec<ResolvedPluginKey>,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

/// What the host applied, echoed while [`Workspace::set_mirrored`] is
/// on: the desktop passes it on to phones.
impl EventEmitter<HostUpdate> for Workspace {}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Workspace {
    pub fn new(
        name: impl Into<String>,
        runs: Vec<RunView>,
        catalog: Catalog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let plugin_requests = crate::plugins::Requests::default();
        let composer = cx.new(|cx| {
            TextInput::new(NEW_RUN_PLACEHOLDER, cx)
                .multiline()
                .takes_images()
        });
        let history_filter = cx.new(|cx| {
            TextInput::new(
                "Filter by run, project, repository, model or stop",
                cx,
            )
        });
        let search = cx.new(|cx| {
            TextInput::new("Search runs, projects, actions", cx)
                .keep_on_submit()
        });
        let query = cx.new(|cx| {
            let mut input =
                TextInput::new("select … from runs", cx).keep_on_submit();
            input.set_text(catalog.store.sample_query.clone(), cx);
            input
        });
        let model_search = cx.new(|cx| TextInput::new("Search models", cx));
        // Fields whose Enter submits through `take_field`, which reads
        // and clears them: they keep their text through Enter.
        let repo_filter =
            cx.new(|cx| TextInput::new("Filter your repositories", cx));
        let project_name = cx.new(|cx| TextInput::new("Project name", cx));
        let pair_address = cx
            .new(|cx| TextInput::new("100.84.12.7:7443", cx).keep_on_submit());
        let pair_code =
            cx.new(|cx| TextInput::new("K7QM-2XPA", cx).keep_on_submit());
        let phone_name =
            cx.new(|cx| TextInput::new("Phone", cx).keep_on_submit());
        let first_task = cx.new(|cx| {
            TextInput::new(
                "Describe the task, for example: the retry loop ignores \
                 retry-after on 429s. Honor it and add tests.",
                cx,
            )
            .multiline()
            .keep_on_submit()
        });
        let pr_title =
            cx.new(|cx| TextInput::new("Title", cx).keep_on_submit());
        let reviewers =
            cx.new(|cx| TextInput::new("@reviewer", cx).keep_on_submit());
        let github_issue_ref =
            cx.new(|cx| TextInput::new("owner/repo#42", cx).keep_on_submit());
        let subscriptions = vec![
            cx.subscribe_in(
                &composer,
                window,
                |ws, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submit(text) => {
                        ws.submit_in(text.clone(), Some(window), cx)
                    }
                },
            ),
            // An image pasted into it is attached.
            cx.subscribe(
                &composer,
                |ws, _, pasted: &heiko_ui_kit::input::PastedImage, cx| {
                    ws.attach_pasted(&pasted.0, cx)
                },
            ),
            // Its popover follows what is typed.
            cx.observe(&composer, |ws, _, cx| ws.composer_changed(cx)),
            // Filters apply as you type.
            cx.observe(&history_filter, |_, _, cx| cx.notify()),
            cx.observe(&model_search, |_, _, cx| cx.notify()),
            cx.observe(&repo_filter, |_, _, cx| cx.notify()),
            // Onboarding's loops pause while the window is in the
            // background.
            cx.observe_window_activation(window, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &search,
                window,
                |ws, _, event: &InputEvent, window, cx| {
                    let InputEvent::Submit(_) = event;
                    ws.pick_first(window, cx);
                },
            ),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.subscribe(&query, |ws, _, event: &InputEvent, cx| {
                let InputEvent::Submit(_) = event;
                ws.run_query(cx);
            }),
            // Enter in either pairing field connects.
            cx.subscribe(&pair_address, |ws, _, _: &InputEvent, cx| {
                ws.connect_typed(cx)
            }),
            cx.subscribe(&pair_code, |ws, _, _: &InputEvent, cx| {
                ws.connect_typed(cx)
            }),
            cx.subscribe(&phone_name, |ws, _, _: &InputEvent, cx| {
                ws.open_heiko(cx)
            }),
            cx.subscribe(&first_task, |ws, _, _: &InputEvent, cx| {
                ws.start_first_run(cx)
            }),
        ];
        composer.read(cx).focus_handle(cx).focus(window, cx);
        let current = runs.first().map(|run| run.id.clone());
        let next_model = catalog.models.default_for("coder");
        let mut workspace = Self {
            name: name.into(),
            runs,
            catalog,
            route: Route::inbox(),
            back_stack: Vec::new(),
            current,
            composer,
            history_filter,
            query,
            query_result: None,
            ui_state: heiko_ui_plugin::UiState::default(),
            crdt: crate::class_a::ClassAState::new(),
            hlc: heiko_crdt::dot::HlcClock::new(
                heiko_crdt::dot::ReplicaId::random(),
            ),
            clock: None,
            tree_inputs: Default::default(),
            tree_widgets: Default::default(),
            searching: false,
            search,
            attachments: Vec::new(),
            events_open: false,
            sheet_open: false,
            queued: HashMap::new(),
            resuming: HashMap::new(),
            seen: HashMap::new(),
            closed: HashSet::new(),
            hovered_run: None,
            forking: None,
            dialog: None,
            next_model,
            next_model_picked: false,
            fork_model: ModelChoice::default(),
            picker: None,
            model_search,
            run_models: HashMap::new(),
            inspector_shown: false,
            details_open: true,
            panel_details: false,
            pictures: std::cell::RefCell::new(HashMap::new()),
            blob_cache: None,
            pane_open: HashSet::new(),
            pane_seen: HashMap::new(),
            pane_title: None,
            zoom: 1.,
            interface_settings: None,
            history_project: None,
            runs_shape_version: 0,
            open_notes: HashSet::new(),
            open_cards: HashMap::new(),
            whole_cards: HashMap::new(),
            stretch_folds: HashMap::new(),
            kept_branch: None,
            landings: HashMap::new(),
            repo_landings: HashSet::new(),
            pushes: HashMap::new(),
            proposed: HashSet::new(),
            setup: Setup::default(),
            pairing: Pairing::default(),
            pair_address,
            pair_code,
            phone_name,
            pull_requests: HashMap::new(),
            branch_code: HashMap::new(),
            plan_alert: None,
            repo_filter,
            repos_expanded: false,
            first_task,
            pr_title,
            reviewers,
            github_issue_ref,
            project: None,
            new_run_issue: None,
            issue_word_open: false,
            open_projects: HashSet::new(),
            switcher_open: false,
            repo_row_menu: None,
            adding_to: AddTo::New(String::new()),
            project_name,
            all_runs: HashSet::new(),
            folded: HashSet::new(),
            project_menu: None,
            composer_unseen: false,
            inbox_at: std::cell::Cell::new(0),
            inbox_frame: std::cell::RefCell::new(None),
            answers: Vec::new(),
            setup_goal: None,
            setup_finished: false,
            setup_motion: Default::default(),
            reduce_motion: false,
            weak: cx.weak_entity(),
            plugin_requests,
            remote_views: None,
            calls: std::collections::VecDeque::new(),
            asker: None,
            phone_views: BTreeMap::new(),
            plugin_focus: None,
            composer_note: None,
            plugins_screen: Default::default(),
            inspector_plugin: None,
            inspector_everywhere: false,
            composer_replaced: std::cell::Cell::new(false),
            composer_back: std::cell::Cell::new(false),
            plugin_keys: Vec::new(),
            slash_selected: 0,
            slash_dismissed: None,
            slash_seen: String::new(),
            composer_draft_shown: String::new(),
            composer_draft_key_loaded: Some("draft.new".to_owned()),
            transcript: ListState::new(0, ListAlignment::Top, px(600.)),
            listed: None,
            follow: true,
            focus: cx.focus_handle(),
            replays: HashMap::new(),
            next_replay: 0,
            asked: HashMap::new(),
            ticking: false,
            phone_preview: false,
            column_tabs: gpui::ScrollHandle::new(),
            revealed_column: std::cell::Cell::new(None),
            mirrored: false,
            frame: None,
            system_bars: None,
            width: NARROW_MAX,
            height: px(900.),
            origin: (0., 0.),
            _subscriptions: subscriptions,
        };
        // Scrolling up stops following new output; back at the bottom,
        // it follows again. The list is busy while it calls this, so the
        // offset is read after.
        let this = cx.entity().downgrade();
        let list = workspace.transcript.clone();
        workspace.transcript.set_scroll_handler(move |_, _, cx| {
            let (this, list) = (this.clone(), list.clone());
            cx.defer(move |cx| {
                let offset = -list.scroll_px_offset_for_scrollbar().y;
                let bottom = list.max_offset_for_scrollbar().y;
                let _ = this.update(cx, |ws, _| {
                    ws.follow = offset >= bottom - px(24.);
                });
            });
        });
        workspace.catalog.settle_projects();
        workspace.restore_projects();
        workspace.rebuild_plugin_keys();
        workspace.mark_all_seen();
        workspace.sync_placeholder(cx);
        workspace
    }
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

/// A plugin's pane of the run in view, drawn: what its bar calls it, and
/// what it shows.
pub(crate) struct DrawnPane {
    pub title: String,
    pub body: gpui::AnyElement,
}
