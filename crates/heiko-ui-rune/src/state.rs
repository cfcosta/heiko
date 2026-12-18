//! Pure Rust shell state, responsive layout breakpoints, navigation reducer,
//! and workspace dispatch for Heiko's Rune interface (ADR 0045, ADR 0075).

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_agent::{event::RunEvent, tool::RunId as AgentRunId};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_data::theme::{NARROW_MAX_PX, PHONE_MAX_PX};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_state::{
    catalog::Catalog,
    models::{Effort, ModelChoice, Speed},
    pairing::PairStep,
    project_workspace::WorkspaceSidebarIndicator,
    route::Route,
    run_display::RunDisplay,
    setup::SetupStep,
    update::HostUpdate,
    workspace::{
        WorkspaceEvent,
        headless::{HeadlessWorkspace, run_attention},
    },
};
use rune::TextEdit;
use serde::{Deserialize, Serialize};

use crate::{
    format::attention_summary,
    machines::{ComposerPopover, ShellOverlay, SyncedEdit},
};

/// Returns the active default agent name from the catalog, falling back to `"coder"`.
pub(crate) fn default_agent(catalog: &Catalog) -> &str {
    if catalog.agent.is_empty() {
        "coder"
    } else {
        catalog.agent.as_str()
    }
}

/// Stable identifier for a run.
pub type RunId = String;

/// Responsive layout tier derived from the viewport width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellLayout {
    /// `width >= NARROW_MAX_PX` (1100 px): sidebar, main panel, and optional right inspector.
    Desktop,
    /// `PHONE_MAX_PX <= width < NARROW_MAX_PX` (720..1100 px): sidebar and main panel.
    Narrow,
    /// `width < PHONE_MAX_PX` (< 720 px): single column, top bar, bottom tabs, slide-over drawer.
    Phone,
}

impl ShellLayout {
    /// Computes the responsive layout tier for a viewport `width` in logical pixels.
    pub fn from_width(width: f32) -> Self {
        if !width.is_finite() || width < PHONE_MAX_PX {
            Self::Phone
        } else if width < NARROW_MAX_PX {
            Self::Narrow
        } else {
            Self::Desktop
        }
    }

    pub const fn allows_inspector(self) -> bool {
        matches!(self, Self::Desktop)
    }

    pub const fn is_phone(self) -> bool {
        matches!(self, Self::Phone)
    }
}

/// Top-level route displayed inside the shell's main content panel.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "screen", content = "id")]
pub enum ShellRoute {
    Inbox,
    Issues,
    Issue(String),
    Runs,
    More,
    NewRun,
    Run(RunId),
    PullRequest(RunId),
    Compare { main: RunId, fork: RunId },
    Plugin { plugin: String, page: String },
    History,
    Models,
    Plugins,
    Repositories,
    Workspace,
    Active,
    Setup,
    Pairing,
}

impl ShellRoute {
    /// Parses a route slug such as `"inbox"`, `"issues"`, `"new_run"`, `"run:run-1"`, `"history"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Some(id) = trimmed.strip_prefix("run:") {
            let id = id.trim();
            return (!id.is_empty()).then(|| Self::Run(id.to_owned()));
        }
        if let Some(id) = trimmed.strip_prefix("issue:") {
            let id = id.trim();
            return (!id.is_empty()).then(|| Self::Issue(id.to_owned()));
        }
        if let Some(id) = trimmed
            .strip_prefix("pull_request:")
            .or_else(|| trimmed.strip_prefix("pr:"))
        {
            let id = id.trim();
            return (!id.is_empty()).then(|| Self::PullRequest(id.to_owned()));
        }
        if let Some(pair) = trimmed.strip_prefix("compare:") {
            let (main, fork) = pair.split_once("..")?;
            let (main, fork) = (main.trim(), fork.trim());
            return (!main.is_empty() && !fork.is_empty()).then(|| {
                Self::Compare {
                    main: main.to_owned(),
                    fork: fork.to_owned(),
                }
            });
        }
        if let Some(rest) = trimmed.strip_prefix("plugin:") {
            let (plugin, page) = rest.split_once('/').unwrap_or((rest, ""));
            let plugin = plugin.trim();
            return (!plugin.is_empty()).then(|| Self::Plugin {
                plugin: plugin.to_owned(),
                page: page.trim().to_owned(),
            });
        }
        match trimmed {
            "inbox" => Some(Self::Inbox),
            "issues" => Some(Self::Issues),
            "runs" => Some(Self::Runs),
            "more" => Some(Self::More),
            "new_run" | "new-run" | "new" => Some(Self::NewRun),
            "history" => Some(Self::History),
            "models" => Some(Self::Models),
            "plugins" => Some(Self::Plugins),
            "repositories" | "repos" => Some(Self::Repositories),
            "workspace" => Some(Self::Workspace),
            "active" => Some(Self::Active),
            "setup" => Some(Self::Setup),
            "pairing" => Some(Self::Pairing),
            _ => None,
        }
    }

    /// Canonical slug string for serialization and testing.
    pub fn slug(&self) -> String {
        match self {
            Self::Inbox => "inbox".to_owned(),
            Self::Issues => "issues".to_owned(),
            Self::Issue(id) => format!("issue:{id}"),
            Self::Runs => "runs".to_owned(),
            Self::More => "more".to_owned(),
            Self::NewRun => "new_run".to_owned(),
            Self::Run(id) => format!("run:{id}"),
            Self::PullRequest(id) => format!("pull_request:{id}"),
            Self::Compare { main, fork } => format!("compare:{main}..{fork}"),
            Self::Plugin { plugin, page } => {
                if page.is_empty() {
                    format!("plugin:{plugin}")
                } else {
                    format!("plugin:{plugin}/{page}")
                }
            }
            Self::History => "history".to_owned(),
            Self::Models => "models".to_owned(),
            Self::Plugins => "plugins".to_owned(),
            Self::Repositories => "repositories".to_owned(),
            Self::Workspace => "workspace".to_owned(),
            Self::Active => "active".to_owned(),
            Self::Setup => "setup".to_owned(),
            Self::Pairing => "pairing".to_owned(),
        }
    }

    /// Human-readable title shown in top bars and breadcrumbs.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Inbox => "Inbox",
            Self::Issues => "Issues",
            Self::Issue(_) => "Issue",
            Self::Runs => "Runs",
            Self::More => "More",
            Self::NewRun => "New run",
            Self::Run(_) => "Run",
            Self::PullRequest(_) => "Review & ship",
            Self::Compare { .. } => "Compare forks",
            Self::Plugin { .. } => "Plugin",
            Self::History => "History",
            Self::Models => "Models",
            Self::Plugins => "Plugins",
            Self::Repositories => "Repositories",
            Self::Workspace => "Workspace",
            Self::Active => "Active work",
            Self::Setup => "Setup",
            Self::Pairing => "Pairing",
        }
    }

    /// Projects a toolkit-free [`Route`] into a [`ShellRoute`].
    pub fn from_workspace_route(route: &Route) -> Self {
        match route {
            Route::Inbox { .. } => Self::Inbox,
            Route::Issues { .. } => Self::Issues,
            Route::Issue { issue } => Self::Issue(issue.clone()),
            Route::Runs => Self::Runs,
            Route::More => Self::More,
            Route::NewRun => Self::NewRun,
            Route::Run(id) => Self::Run(id.0.to_string()),
            Route::PullRequest(id) => Self::PullRequest(id.0.to_string()),
            Route::Compare { main, fork } => Self::Compare {
                main: main.0.to_string(),
                fork: fork.0.to_string(),
            },
            Route::Plugin { plugin, page, .. } => Self::Plugin {
                plugin: plugin.clone(),
                page: page.clone(),
            },
            Route::History => Self::History,
            Route::Models => Self::Models,
            Route::Plugins => Self::Plugins,
            Route::Repositories => Self::Repositories,
            Route::Workspace => Self::Workspace,
            Route::Active => Self::Active,
            Route::Setup(_) => Self::Setup,
            Route::Pair(_) => Self::Pairing,
        }
    }

    /// Translates this [`ShellRoute`] into a toolkit-free [`Route`].
    pub fn to_workspace_route(&self) -> Route {
        match self {
            Self::Inbox => Route::inbox(),
            Self::Issues => Route::board(),
            Self::Issue(issue) => Route::issue(issue.clone()),
            Self::Runs => Route::Runs,
            Self::More => Route::More,
            Self::NewRun => Route::NewRun,
            Self::Run(id) => Route::Run(AgentRunId(id.as_str().into())),
            Self::PullRequest(id) => {
                Route::PullRequest(AgentRunId(id.as_str().into()))
            }
            Self::Compare { main, fork } => Route::Compare {
                main: AgentRunId(main.as_str().into()),
                fork: AgentRunId(fork.as_str().into()),
            },
            Self::Plugin { plugin, page } => Route::Plugin {
                plugin: plugin.clone(),
                page: page.clone(),
                params: Default::default(),
            },
            Self::History => Route::History,
            Self::Models => Route::Models,
            Self::Plugins => Route::Plugins,
            Self::Repositories => Route::Repositories,
            Self::Workspace => Route::Workspace,
            Self::Active => Route::Active,
            Self::Setup => Route::Setup(SetupStep::Welcome),
            Self::Pairing => Route::Pair(PairStep::Welcome),
        }
    }
}

/// Host-local desktop action requested by the Rune shell or a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "action", content = "target")]
pub enum DesktopAction {
    OpenUrl(String),
    RevealPath(PathBuf),
    OpenPath(PathBuf),
    OpenInEditor {
        dir: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<PathBuf>,
    },
    OpenTerminal {
        dir: PathBuf,
    },
}

/// On-demand view of a waiting run in the Inbox, computed from [`HeadlessWorkspace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitingInboxRun {
    pub(crate) id: String,
    pub(crate) run_id: RunId,
    pub(crate) title: String,
    pub(crate) summary: String,
    pub(crate) display: RunDisplay,
}

/// Resolved attention item shown on the Inbox Done tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedInboxItem {
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    pub title: String,
    pub summary: String,
    pub resolution: String,
}

pub(crate) fn inbox_plugin_resolution_id(plugin: &str, item: &str) -> String {
    format!("inbox-plugin/{plugin}/{item}")
}

/// One of the shell's own slash commands, as the composer popover
/// suggests it. A plugin's is a `heiko_ui_plugin::manifest::SlashCommand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInSlashCommand {
    pub name: &'static str,
    pub hint: &'static str,
    pub summary: &'static str,
}

/// Built-in slash commands shown when the composer starts with `/`.
pub const SLASH_COMMANDS: &[BuiltInSlashCommand] = &[
    BuiltInSlashCommand {
        name: "/goal",
        hint: "/goal --budget 2m",
        summary: "Run until verification passes within a token budget",
    },
    BuiltInSlashCommand {
        name: "/plan",
        hint: "/plan",
        summary: "Draft a step-by-step plan before editing files",
    },
    BuiltInSlashCommand {
        name: "/review",
        hint: "/review",
        summary: "Review the current branch changes for defects",
    },
    BuiltInSlashCommand {
        name: "/models",
        hint: "/models",
        summary: "Open model selection",
    },
    BuiltInSlashCommand {
        name: "/clear",
        hint: "/clear",
        summary: "Clear the draft composer",
    },
];

/// One image attached to the prompt composer (e.g. via clipboard paste).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerImage {
    /// Human-readable label shown in the chip (filename or `"Image 1"`).
    pub label: String,
    /// Image MIME type (e.g. `"image/png"`, `"image/jpeg"`).
    pub mime_type: String,
    /// Base64-encoded image bytes for [`heiko_ai::message::ImageContent`].
    pub data: String,
    /// Decoded byte length, used for compact size display.
    pub byte_len: usize,
    /// Optional pixel dimensions `(width, height)` when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<(u32, u32)>,
}

impl ComposerImage {
    /// Builds a [`ComposerImage`] from raw image bytes.
    pub fn from_bytes(
        label: impl Into<String>,
        mime_type: impl Into<String>,
        bytes: &[u8],
        dimensions: Option<(u32, u32)>,
    ) -> Self {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        Self {
            label: label.into(),
            mime_type: mime_type.into(),
            data: STANDARD.encode(bytes),
            byte_len: bytes.len(),
            dimensions,
        }
    }

    /// An attachment from the wire image `image`, labelled `label`.
    pub fn from_image_content(
        label: impl Into<String>,
        image: heiko_ai::message::ImageContent,
    ) -> Self {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let byte_len = STANDARD
            .decode(&image.data)
            .map_or(image.data.len() * 3 / 4, |bytes| bytes.len());
        Self {
            label: label.into(),
            mime_type: image.mime_type,
            data: image.data,
            byte_len,
            dimensions: None,
        }
    }

    /// Converts this attachment into the wire [`heiko_ai::message::ImageContent`].
    pub fn into_image_content(self) -> heiko_ai::message::ImageContent {
        heiko_ai::message::ImageContent {
            data: self.data,
            mime_type: self.mime_type,
        }
    }

    /// Compact human-readable metadata (dimensions and/or byte size).
    pub fn size_label(&self) -> String {
        let size = format_byte_size(self.byte_len);
        match self.dimensions {
            Some((w, h)) => format!("{w}×{h} · {size}"),
            None => size,
        }
    }
}

fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub(crate) fn resolve_workspace_project_id(
    ws: &HeadlessWorkspace,
) -> Option<ProjectId> {
    ws.active_project_id()
}

/// Discrete event recorded by the shell reducer for inspection in tests and `RuneScreenRunner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum ShellEvent {
    Navigated { from: ShellRoute, to: ShellRoute },
    Resized { width: u32, layout: ShellLayout },
    PhoneDrawerChanged { open: bool },
    InspectorChanged { open: bool },
    SearchChanged { open: bool },
    ProjectSelected { project_id: String },
    WorkspaceRepositoryFiltered { repository: Option<String> },
    PromptSubmitted { route: ShellRoute, prompt: String },
}

#[derive(Default)]
struct ShellObservation(Option<Vec<ShellEvent>>);

impl ShellObservation {
    fn record(&mut self, make: impl FnOnce() -> ShellEvent) {
        if let Some(events) = &mut self.0 {
            events.push(make());
        }
    }
}

impl Clone for ShellObservation {
    fn clone(&self) -> Self {
        // Each shell clone is a different instance, with its own observer.
        Self::default()
    }
}

/// Delivery state of a steering message sent while a run is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteeringDelivery {
    /// Emitted to the host, awaiting `HostUpdate::Steered` acknowledgment.
    Sending,
    /// Accepted by the host and waiting for the agent to read it.
    Queued,
    /// The run was cancelled before the agent read this message.
    Cancelled,
    /// The host could not send this message.
    Failed,
}

/// A host alert shown on the run screen that was open when it arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAlert {
    pub run: RunId,
    pub title: String,
    pub message: String,
}

/// The source composer input consumed by a fork, held until success or dismissal.
#[derive(Clone, Debug)]
pub(crate) struct ForkIntent {
    pub(crate) request: String,
    pub(crate) turn: Option<u32>,
    pub(crate) prompt: String,
    model: ModelChoice,
    pub(crate) images: Vec<ComposerImage>,
    pub(crate) error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ComposerSave {
    plugin: &'static str,
    request: Option<String>,
    draft: heiko_crdt::egwalker::DraftSlot,
    pub(crate) error: Option<String>,
}

impl ComposerSave {
    pub(crate) fn pending(&self) -> bool {
        self.request.is_some()
    }

    pub(crate) fn submitted_text(&self) -> &str {
        self.draft.as_str().unwrap_or_default()
    }
}

/// One steering message waiting to be read (or retained after an unread stop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSteer {
    pub id: u64,
    pub text: String,
    pub delivery: SteeringDelivery,
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub images: Vec<ComposerImage>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Actions applied to [`RuneShellState`] by UI handlers, keyboard shortcuts, or tests.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellAction {
    Navigate(ShellRoute),
    GoBack,
    Resize(f32),
    TogglePhoneDrawer,
    ToggleInspector,
    OpenSearch,
    CloseSearch,
    ToggleSearch,
    ToggleComposerPopover(ComposerPopover),
    DismissTopOverlay,
    SelectProject(String),
    SubmitPrompt,
    SaveForLater,
    AttachComposerImage(ComposerImage),
    RemoveComposerImage(usize),
    ApplySlashCommand(String),
    StopActiveRun,
    ForkActiveRun,
    ForkActiveRunAt(u32),
    ToggleRunTree(RunId),
    ActivateModel(String),
    SetEffort(heiko_ui_state::models::Effort),
    SetSpeed(Speed),
    SelectIssue(Option<String>),
    TogglePlugin(String),
    ToggleInspectorEvents,
    SelectInboxItem(String),
    SetInboxDone(bool),
}

/// Shared cache of resolved [`heiko_ui_plugin::tree::Node::Fetched`] subtrees
/// keyed by `(plugin, key)`. `None` indicates an in-flight fetch.
pub type FetchedTreeCache = Arc<
    Mutex<
        HashMap<
            (String, String),
            Option<Result<Arc<heiko_ui_plugin::tree::Node>, String>>,
        >,
    >,
>;

/// In-flight shipping request sent to the host for one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShipPending {
    Writing,
    Opening,
    Merging,
}

/// Minimal per-run client-side shipping state: in-flight request, last error,
/// and unsent draft title/body edits before opening.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ShipRequest {
    pub(crate) pending: Option<ShipPending>,
    pub(crate) error: Option<String>,
    pub(crate) edits: Vec<heiko_ui_state::pull_request::PrDraftEdit>,
}

/// One pull request's title and description fields (issue #104).
#[derive(Debug, Clone, Default)]
pub(crate) struct PrInput {
    pub(crate) title: TextEdit,
    pub(crate) body: TextEdit,
}

/// Complete Rune shell state (Rune frontend state).
#[derive(Clone)]
pub struct RuneShellState {
    pub(crate) project_picker: crate::shell::project_picker::Picker,
    pub(crate) window_root: crate::shell::root::ActiveRoot,
    pub(crate) client_editors: crate::shell::client_fields::LocalEditors,
    pub(crate) packaged_root_recovery: bool,
    pub(crate) packaged_root_recovery_reason: Option<String>,
    /// Authoritative toolkit-free workspace state (`heiko-ui-state`).
    pub workspace: Arc<Mutex<HeadlessWorkspace>>,
    /// Outgoing [`WorkspaceEvent`]s produced by UI interactions for `Host::drive`
    /// or `remote::drive` (and inspected by Luau `t.screen` tests).
    pub pending_workspace_events: Vec<WorkspaceEvent>,
    /// Remote shell connection state: `None` on desktop, `Some(connected)` on phone.
    pub(crate) remote_connection: Option<bool>,
    /// Cached [`heiko_ui_plugin::tree::Node::Fetched`] subtrees keyed by
    /// `(plugin, key)`. `None` means a fetch is currently in flight.
    pub fetched_trees: FetchedTreeCache,
    /// Outgoing `PluginFetch` requests queued during `view()` / `plugin_tree()`.
    pub pending_fetches: Arc<Mutex<Vec<(String, String, serde_json::Value)>>>,
    /// The source run and request ID of the fork to open on completion.
    pub(crate) pending_open_fork: Option<(Route, Option<ProjectId>, String)>,
    pub(crate) forks: HashMap<RunId, ForkIntent>,
    pub(crate) issue_edits: HashMap<
        (&'static str, String, String),
        crate::issue_controls::PendingIssueEdit,
    >,
    /// Typed desktop host actions requested by the UI or plugins (URLs, editor, terminal, file reveal).
    pub desktop_actions: Vec<DesktopAction>,
    /// Strings requested to copy to the system clipboard (`Request::Copy`).
    pub pending_clipboard: Vec<String>,
    /// Whether the shell renders a centered 390×844 phone preview inside a
    /// desktop window (`--phone` / `app:preview()`).
    pub phone_preview: bool,
    /// Current logical viewport `(width, height)`.
    pub window_size: (f32, f32),
    /// Expanded repository row on the Repositories screen.
    pub repo_row_menu: Option<RepoId>,
    pub(crate) repository_focus: Option<RepoId>,
    pub(crate) repository_operations: crate::shell::RepositoryOperations,
    /// The desktop host can open a repository folder picker.
    pub local_repo_folders_available: bool,
    pub(crate) local_repo_add: crate::shell::repository_folder::Flow,
    /// Whether the repository list in Setup is expanded past the initial 20.
    pub repos_expanded: bool,
    /// Mutually exclusive inline popover above the prompt composer.
    pub composer_popover: ComposerPopover,
    slash_suggestions_dismissed: bool,
    /// Selected reasoning effort for new/steered/forked runs.
    pub selected_effort: heiko_ui_state::models::Effort,
    pub selected_speed: Speed,
    /// Whether the Inspector's Events section is expanded.
    pub inspector_events_open: bool,
    /// Selected transcript item `(run_id, item_id)` for direct-bridge state.
    pub(crate) transcript_selected: Option<(heiko_agent::tool::RunId, String)>,
    /// Whether the transcript list is following the tail.
    pub(crate) transcript_follow_tail: bool,
    /// Pending jump-to-latest request from direct Luau dispatch.
    pub(crate) transcript_jump_to_latest: bool,
    /// Selected inspector panel tab `(run_id, section_id)` for direct-bridge state.
    pub(crate) inspector_selected: Option<(heiko_agent::tool::RunId, String)>,
    /// Whether the narrow-viewport inspector drawer overlay is currently open.
    pub(crate) inspector_drawer_open: bool,
    /// Active suggestion index in the composer slash popover.
    pub(crate) slash_active_index: Option<usize>,
    /// Dismissed slash query `(draft_key, composer_text)`.
    pub(crate) slash_dismissed: Option<(Option<String>, String)>,
    /// Expanded tool cards `(run_id, call_id)` on run/inbox screens.
    pub expanded_cards: HashSet<(String, String)>,
    /// Selected repository on the Review & ship screen (`(run_id, repo)`).
    pub(crate) review_selected_repo: Option<(heiko_agent::tool::RunId, String)>,
    /// Per-run in-flight ship requests, last ship errors, and unsent draft edits.
    pub(crate) ship_requests:
        std::collections::BTreeMap<heiko_agent::tool::RunId, ShipRequest>,
    /// Pending drop-fork confirmation on Compare forks (`(main_id, fork_id)`).
    pub(crate) compare_drop_confirm:
        Option<(heiko_agent::tool::RunId, heiko_agent::tool::RunId)>,
    /// In-flight or undelivered steering messages keyed by run ID.
    pub pending_steers: HashMap<RunId, Vec<PendingSteer>>,
    next_steer_id: u64,
    settled_steers: HashMap<RunId, HashSet<String>>,
    /// Most recent host alert, shown on the run that was on screen when it
    /// came (a refused fork checkpoint, a message that could not be sent).
    pub run_alert: Option<RunAlert>,
    /// Optional partial Class B Merkle replica snapshot pinned to a confirmed
    /// generation; cleared automatically once a newer generation publishes.
    #[allow(dead_code)]
    pub(crate) transcript_merkle:
        Option<(u64, heiko_ui_state::class_b::ClassBMerkle)>,
    pub(crate) models_page_error: Option<&'static str>,
    pub(crate) open_model_selector: Option<String>,
    pub client_scope: Option<heiko_ui_state::pairing::ClientScope>,
    pub(crate) setup_route: Option<heiko_ui_state::setup::SetupStep>,
    pub(crate) setup_revision: u64,
    pair_scope: Option<(
        heiko_ui_state::pairing::PairStep,
        heiko_ui_state::pairing::Progress,
        Option<heiko_ui_state::pairing::Computer>,
    )>,
    pub(crate) pair_revision: u64,
    pub(crate) agent_form: crate::shell::agent_form::Form,
    pub(crate) secret_entry: crate::shell::secret_entry::Entry,
    pub(crate) effect_confirmations:
        crate::shell::create_confirmation::Confirmations,
    /// Collapsed root branches in the sidebar, shared with the phone drawer.
    pub(crate) collapsed_run_trees: HashSet<RunId>,
    /// Runs for which a `Cancel` request is currently in flight.
    pub cancelling_runs: HashSet<RunId>,
    pub setup_project_name: SyncedEdit,
    pub setup_repo_filter: SyncedEdit,
    pub setup_first_task: SyncedEdit,
    pub workspace_commit_title: SyncedEdit,
    pub(crate) workspace_ui:
        std::collections::BTreeMap<ProjectId, crate::workspace_view::WorkspaceUiState>,
    pub pair_address: SyncedEdit,
    pub pair_code: TextEdit,
    pub(crate) local_plugin_ui: HashMap<
        &'static str,
        std::collections::BTreeMap<String, serde_json::Value>,
    >,
    pub(crate) transient_plugin_ui: HashMap<
        &'static str,
        std::collections::BTreeMap<String, serde_json::Value>,
    >,
    pub(crate) transient_plugin_settings:
        HashMap<&'static str, Option<heiko_ui_plugin::PluginValue>>,
    pub(crate) transient_plugin_scope: Option<(Route, Option<ProjectId>)>,
    pub(crate) page_plugin_ui: HashMap<
        &'static str,
        std::collections::BTreeMap<String, serde_json::Value>,
    >,
    pub(crate) plugin_saves:
        HashMap<(&'static str, String), crate::plugins::PendingPluginSave>,
    pub plugin_inputs: HashMap<String, TextEdit>,
    /// Non-secret plugin inputs mapped from `"{plugin}:{key}"` to
    /// `(plugin, key)` so remote CRDT merges update already-mounted fields
    /// while secret inputs remain strictly local.
    pub(crate) synced_plugin_inputs: HashMap<String, (String, String)>,
    /// The pull request title and description fields, by run and
    /// repository (issue #104): their text is the workspace's
    /// [`HeadlessWorkspace::pull_request_text`], kept here for the
    /// cursor.
    pub(crate) pr_inputs: HashMap<(heiko_agent::tool::RunId, String), PrInput>,
    /// Last composer draft key projected from `HeadlessWorkspace`, used to
    /// distinguish route/project/preview switches (`replace_text`) from
    /// in-place remote merges (`amend_text`, preserving caret position).
    pub(crate) composer_draft_key: Option<String>,
    composer_saves: HashMap<String, ComposerSave>,
    pub(crate) focus_plugin_composer: bool,
    pub route: ShellRoute,
    pub layout: ShellLayout,
    pub viewport_width: f32,
    /// Mutually exclusive full-shell overlay (`Search` or `PhoneDrawer`).
    pub overlay: ShellOverlay,
    pub inspector_open: bool,
    pub selected_project: Option<String>,
    pub resolved_inbox: Vec<ResolvedInboxItem>,
    pub composer: TextEdit,
    /// Images attached to the active composer draft (via clipboard paste).
    pub composer_images: Vec<ComposerImage>,
    /// Draft-keyed composer media store backing `Point::Composer` attachments.
    pub(crate) draft_media:
        crate::shell::luau_root::ui_state::run::media_store::DraftMediaStore,
    pub(crate) openrouter_signin: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::openrouter_account::Tracker>,
    >,
    pub(crate) google_signin: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::google_account::Tracker>,
    >,
    pub(crate) chatgpt_signin: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::chatgpt_account::Tracker>,
    >,
    pub(crate) decide_key_entry: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::decide_settings::KeyEntryState>,
    >,
    pub(crate) agent_keys_entry: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::agent_keys::KeyEntryState>,
    >,
    pub search_input: TextEdit,
    pub(crate) search_revision: u64,
    observation: ShellObservation,
}

impl Default for RuneShellState {
    fn default() -> Self {
        Self::new(1440.0)
    }
}

impl RuneShellState {
    /// Creates an empty workspace and shell sized for `viewport_width`.
    pub fn new(viewport_width: f32) -> Self {
        Self::new_workspace(viewport_width)
    }

    /// Creates an empty workspace with a random replica ID.
    pub fn new_workspace(viewport_width: f32) -> Self {
        Self::from_workspace(
            HeadlessWorkspace::new(ReplicaId::random()),
            viewport_width,
        )
    }

    /// Creates shell state from a live [`HeadlessWorkspace`].
    pub fn from_workspace(
        workspace: HeadlessWorkspace,
        viewport_width: f32,
    ) -> Self {
        let mut state = Self {
            window_root: crate::shell::root::ActiveRoot::Bundled,
            client_editors: Default::default(),
            packaged_root_recovery: false,
            packaged_root_recovery_reason: None,
            workspace: Arc::new(Mutex::new(workspace)),
            pending_workspace_events: Vec::new(),
            remote_connection: None,
            fetched_trees: Arc::new(Mutex::new(HashMap::new())),
            pending_fetches: Arc::new(Mutex::new(Vec::new())),
            pending_open_fork: None,
            forks: HashMap::new(),
            issue_edits: HashMap::new(),
            desktop_actions: Vec::new(),
            pending_clipboard: Vec::new(),
            phone_preview: false,
            window_size: (viewport_width, 900.0),
            repo_row_menu: None,
            repository_focus: None,
            repository_operations: Default::default(),
            local_repo_folders_available: true,
            local_repo_add: Default::default(),
            repos_expanded: false,
            composer_popover: ComposerPopover::Closed,
            slash_suggestions_dismissed: false,
            selected_effort: heiko_ui_state::models::Effort::Medium,
            selected_speed: Speed::Standard,
            inspector_events_open: false,
            transcript_selected: None,
            transcript_follow_tail: true,
            transcript_jump_to_latest: false,
            inspector_selected: None,
            inspector_drawer_open: false,
            slash_active_index: None,
            slash_dismissed: None,
            expanded_cards: HashSet::new(),
            review_selected_repo: None,
            ship_requests: std::collections::BTreeMap::new(),
            compare_drop_confirm: None,
            pending_steers: HashMap::new(),
            next_steer_id: 1,
            settled_steers: HashMap::new(),
            run_alert: None,
            transcript_merkle: None,
            models_page_error: None,
            open_model_selector: None,
            project_picker: Default::default(),
            client_scope: None,
            setup_route: None,
            setup_revision: 0,
            pair_scope: None,
            pair_revision: 0,
            agent_form: Default::default(),
            effect_confirmations: Default::default(),
            secret_entry: Default::default(),
            collapsed_run_trees: HashSet::new(),
            cancelling_runs: HashSet::new(),
            setup_project_name: SyncedEdit::default(),
            setup_repo_filter: SyncedEdit::default(),
            setup_first_task: SyncedEdit::default(),
            workspace_commit_title: SyncedEdit::default(),
            workspace_ui: std::collections::BTreeMap::new(),
            pair_address: SyncedEdit::default(),
            pair_code: TextEdit::new("").secure(),
            local_plugin_ui: HashMap::new(),
            transient_plugin_ui: HashMap::new(),
            transient_plugin_settings: HashMap::new(),
            transient_plugin_scope: None,
            page_plugin_ui: HashMap::new(),
            plugin_saves: HashMap::new(),
            plugin_inputs: HashMap::new(),
            synced_plugin_inputs: HashMap::new(),
            pr_inputs: HashMap::new(),
            composer_draft_key: None,
            composer_saves: HashMap::new(),
            focus_plugin_composer: false,
            route: ShellRoute::Inbox,
            layout: ShellLayout::from_width(viewport_width),
            viewport_width,
            overlay: ShellOverlay::None,
            inspector_open: true,
            selected_project: None,
            resolved_inbox: Vec::new(),
            composer: TextEdit::default(),
            composer_images: Vec::new(),
            draft_media:
                crate::shell::luau_root::ui_state::run::media_store::DraftMediaStore::default(),
            openrouter_signin: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::openrouter_account::Tracker::default(),
            )),
            google_signin: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::google_account::Tracker::default(),
            )),
            chatgpt_signin: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::chatgpt_account::Tracker::default(),
            )),
            decide_key_entry: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::decide_settings::KeyEntryState::default(),
            )),
            agent_keys_entry: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::agent_keys::KeyEntryState::default(),
            )),
            search_input: TextEdit::default(),
            search_revision: 0,
            observation: ShellObservation::default(),
        };
        state.reconcile_workspace();
        state
    }

    /// Pastes a small synthetic PNG into the active composer draft via
    /// `DraftMediaStore` (used by screen tests).
    pub fn composer_media_paste_png(
        &mut self,
        label: Option<&str>,
    ) -> Result<Vec<String>, &'static str> {
        let target = self
            .draft_media
            .capture_paste_target(self)
            .ok_or("stale_target")?;
        self.composer_media_complete_paste(
            target.draft_key,
            target.project,
            target.editor_epoch,
            label,
        )
    }

    /// Attempts to paste an oversized PNG (> MAX_IMAGE_BYTES) into the active
    /// composer draft and returns the rejection reason.
    pub fn composer_media_paste_oversized(
        &mut self,
    ) -> Result<Vec<String>, &'static str> {
        let Some(target) = self.draft_media.capture_paste_target(self) else {
            return Err("stale_target");
        };
        if !self.draft_media.supported {
            return Err("unsupported_device");
        }
        if !target.matches(self, self.draft_media.editor_epoch()) {
            return Err("stale_target");
        }
        Err("oversized")
    }

    /// Captures the active composer `(draft_key, project, editor_epoch)` paste
    /// target.
    pub fn composer_media_capture_target(
        &self,
    ) -> Option<(String, Option<String>, u64)> {
        let target = self.draft_media.capture_paste_target(self)?;
        Some((target.draft_key, target.project, target.editor_epoch))
    }

    /// Completes a clipboard PNG paste against a previously captured target.
    pub fn composer_media_complete_paste(
        &mut self,
        draft_key: String,
        project: Option<String>,
        editor_epoch: u64,
        label: Option<&str>,
    ) -> Result<Vec<String>, &'static str> {
        let target =
            crate::shell::luau_root::ui_state::run::media_store::PasteTarget {
                draft_key,
                project,
                editor_epoch,
            };
        let png = rune::clipboard::ClipboardImage::from_rgba(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0,
                255,
            ],
        )
        .expect("valid 2x2 PNG");
        let content = rune::ClipboardContent::new("").with_image(png);
        let mut store = std::mem::take(&mut self.draft_media);
        let result = store.complete_paste(self, &target, &content);
        if let Ok(ref ids) = result
            && let Some(label) = label
            && let Some(id) = ids.first()
        {
            store.rename_attachment(&target.draft_key, id, label);
        }
        self.draft_media = store;
        result.map_err(|err| {
            use crate::shell::luau_root::ui_state::run::media_store::PasteRejection;
            match err {
                PasteRejection::UnsupportedDevice => "unsupported_device",
                PasteRejection::StaleTarget => "stale_target",
                PasteRejection::Empty => "empty",
                PasteRejection::Oversized => "oversized",
                PasteRejection::UnsupportedFormat => "unsupported_format",
            }
        })
    }

    /// Bumps the composer editor epoch, invalidating in-flight paste targets.
    pub fn composer_media_bump_editor_epoch(&mut self) -> u64 {
        self.draft_media.bump_editor_epoch()
    }

    /// Sets whether image paste is supported on this device.
    pub fn composer_media_set_supported(&mut self, supported: bool) {
        self.draft_media.supported = supported;
    }

    pub(crate) fn active_draft_key(&self) -> Option<String> {
        self.with_workspace(|ws| ws.composer_draft_key())
    }

    /// Returns all image attachments for the active composer draft (combining
    /// the draft-scoped `draft_media` store with any legacy `composer_images`).
    pub(crate) fn active_composer_images(&self) -> Vec<ComposerImage> {
        let mut images = self
            .active_draft_key()
            .as_deref()
            .map(|key| {
                self.draft_media
                    .attachments_for(key)
                    .iter()
                    .map(|item| item.image.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        images.extend(self.composer_images.iter().cloned());
        images
    }

    /// Number of image attachments on the active composer draft.
    pub fn active_composer_image_count(&self) -> usize {
        let draft_count = self
            .active_draft_key()
            .as_deref()
            .map(|key| self.draft_media.attachments_for(key).len())
            .unwrap_or(0);
        draft_count + self.composer_images.len()
    }

    pub(crate) fn has_active_composer_images(&self) -> bool {
        self.active_composer_image_count() > 0
    }

    fn push_composer_image_to_active_draft(&mut self, image: ComposerImage) {
        if let Some(key) = self.active_draft_key() {
            self.draft_media.push_attachment(key, image);
        } else {
            self.composer_images.push(image);
        }
    }

    fn take_active_composer_images(
        &mut self,
        draft_key: Option<&str>,
    ) -> Vec<ComposerImage> {
        let mut images = draft_key
            .map(|key| {
                self.draft_media.freeze_submission(
                    format!("submit-{key}"),
                    key,
                    "",
                )
            })
            .unwrap_or_default();
        images.extend(std::mem::take(&mut self.composer_images));
        images
    }

    fn clear_active_composer_images(&mut self) -> bool {
        let cleared_draft = self
            .active_draft_key()
            .as_deref()
            .is_some_and(|key| self.draft_media.clear(key));
        let cleared_legacy = !self.composer_images.is_empty();
        self.composer_images.clear();
        cleared_draft || cleared_legacy
    }

    fn lock_workspace(&self) -> std::sync::MutexGuard<'_, HeadlessWorkspace> {
        self.workspace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit_workspace_event(
        &mut self,
        f: impl FnOnce(&mut HeadlessWorkspace) -> Option<WorkspaceEvent>,
    ) {
        let event = {
            let mut ws = self.lock_workspace();
            f(&mut ws)
        };
        if let Some(ev) = event {
            self.pending_workspace_events.push(ev);
        }
    }

    /// Runs `f` with a read lock on the underlying [`HeadlessWorkspace`].
    pub fn with_workspace<R>(
        &self,
        f: impl FnOnce(&HeadlessWorkspace) -> R,
    ) -> R {
        f(&self.lock_workspace())
    }

    /// Runs `f` with a write lock on the underlying [`HeadlessWorkspace`] and
    /// collects any [`WorkspaceEvent`]s it returns.
    pub fn update_workspace<R>(
        &mut self,
        f: impl FnOnce(&mut HeadlessWorkspace) -> (R, Vec<WorkspaceEvent>),
    ) -> R {
        let (out, events) = {
            let ws_arc = Arc::clone(&self.workspace);
            let mut ws = ws_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Push any local Rune TextEdit edits into `ws.fields` before
            // running `f` so workspace actions (like `toggle_repo` or
            // `clone_selected`) see what the user typed and never clobber it.
            self.setup_project_name
                .push_to_workspace(|v| ws.fields.project_name.set_text(v));
            self.setup_repo_filter
                .push_to_workspace(|v| ws.fields.repo_filter.set_text(v));
            self.setup_first_task
                .push_to_workspace(|v| ws.edit_first_task(v));
            self.pair_address
                .push_to_workspace(|v| ws.fields.pair_address.set_text(v));
            if let Some(proj_id) = ws.active_project_id() {
                self.workspace_commit_title.push_to_workspace(|v| {
                    self.workspace_ui
                        .entry(proj_id)
                        .or_default()
                        .commit_title =
                        crate::workspace_view::sanitize_single_line(&v);
                });
            }
            f(&mut ws)
        };
        self.pending_workspace_events.extend(events);
        self.reconcile_workspace();
        out
    }

    /// Navigates the underlying [`HeadlessWorkspace`] to `route`.
    pub fn navigate_workspace(&mut self, route: Route) {
        self.update_workspace(|ws| {
            let events = ws.navigate(route);
            ((), events)
        });
        self.overlay.dismiss();
    }

    /// Switches to a top-level phone [`Tab`](heiko_ui_state::route::Tab),
    /// clearing back history so the tab opens at root.
    pub fn switch_workspace_tab(&mut self, tab: heiko_ui_state::route::Tab) {
        self.update_workspace(|ws| {
            let events = ws.switch_tab(tab);
            ((), events)
        });
        self.overlay.dismiss();
    }

    pub(crate) fn workspace_back(&mut self) {
        self.composer_popover.close();
        let from = self.route.clone();
        self.update_workspace(|ws| ((), ws.go_back()));
        let to = self.route.clone();
        if from != to {
            self.observation
                .record(|| ShellEvent::Navigated { from, to });
        }
    }

    /// Applies one [`HostUpdate`] to the underlying [`HeadlessWorkspace`],
    /// returning what applying it derived for phones
    /// (`Applied::mirror_updates`).
    pub fn apply_host_update(
        &mut self,
        update: &HostUpdate,
        now_nanos: u64,
    ) -> Vec<HostUpdate> {
        if let HostUpdate::Setup(
            heiko_ui_state::setup::SetupUpdate::LocalRepoAdded {
                request,
                result,
            },
        ) = update
        {
            crate::shell::repository_folder::finish(self, request, result);
        }
        let (mut events, derived) = {
            let ws_arc = Arc::clone(&self.workspace);
            let mut ws = ws_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let has_draft_media =
                ws.composer_draft_key().as_deref().is_some_and(|key| {
                    !self.draft_media.attachments_for(key).is_empty()
                });
            if !self.composer_images.is_empty() || has_draft_media {
                ws.keep_composing();
            }
            self.setup_first_task
                .push_to_workspace(|v| ws.edit_first_task(v));
            let applied = ws.apply(update, now_nanos);
            (applied.events, applied.mirror_updates)
        };
        match update {
            // If the forge just signed in during a BeforeRepositories plugin
            // step, advance onboarding to the Repos step automatically.
            HostUpdate::Catalog(_) => {
                let steps = crate::plugins::plugin_setup_meta(self);
                let forge_events = {
                    let mut ws = self.lock_workspace();
                    if ws.synced.catalog.pull_requests {
                        ws.forge_signed_in(&steps)
                    } else {
                        Vec::new()
                    }
                };
                events.extend(forge_events);
            }
            HostUpdate::PluginReply {
                plugin,
                reply,
                setup_scope,
                ..
            } if setup_scope.as_deref().is_none_or(|scope| {
                crate::shell::accepts_setup_reply(self, plugin, scope)
            }) =>
            {
                crate::plugins::dispatch_plugin_reply(
                    self,
                    plugin,
                    reply.clone(),
                    setup_scope.as_deref(),
                );
            }
            HostUpdate::PluginActionFinished {
                plugin,
                request,
                error,
            } => {
                let err = error.as_deref();
                self.finish_composer_save(plugin, request, err);
                crate::plugins::finish_plugin_save(self, plugin, request, err);
                crate::issue_controls::finish_issue_edit(
                    self, plugin, request, err,
                );
                crate::shell::finish_issue_triage(self, plugin, request, err);
                crate::shell::luau_root::client_surfaces::notify_plugin_action_finished(
                    self, plugin, request, err,
                );
                crate::shell::luau_root::ui_dispatch::agents::finish_notice_action(
                    self, plugin, request, err,
                );
                crate::shell::luau_root::ui_dispatch::agents::finish_wake_action(
                    self, plugin, request, err,
                );
            }
            HostUpdate::PluginFetched { plugin, key, reply }
                if crate::shell::accepts_scoped_plugin_fetch(
                    self, plugin, key,
                ) =>
            {
                let decoded = if let Some(err) =
                    reply.get("error").and_then(serde_json::Value::as_str)
                {
                    Err(err.to_owned())
                } else if let Some(tree) = reply.get("tree") {
                    Ok(Arc::new(heiko_ui_plugin::tree::Node::read(tree)))
                } else {
                    Ok(Arc::new(heiko_ui_plugin::tree::Node::read(reply)))
                };
                if let Ok(mut cache) = self.fetched_trees.lock() {
                    cache.insert((plugin.clone(), key.clone()), Some(decoded));
                }
            }
            HostUpdate::Snapshot(_) => {
                let snaps: Vec<_> = self.with_workspace(|ws| {
                    ws.synced
                        .project_workspaces
                        .iter()
                        .map(|(p, s)| (p.clone(), s.clone()))
                        .collect()
                });
                for (project, snapshot) in snaps {
                    events.extend(
                        self.workspace_ui
                            .entry(project)
                            .or_default()
                            .on_snapshot(&snapshot),
                    );
                }
            }
            HostUpdate::ClassADelta(_) => {
                let listed: Option<std::collections::HashSet<ProjectId>> = self
                    .with_workspace(|ws| {
                        (!ws.synced.catalog.projects.is_empty()).then(|| {
                            ws.synced
                                .catalog
                                .listed_projects()
                                .map(|p| p.id.clone())
                                .collect()
                        })
                    });
                if let Some(listed) = listed {
                    self.workspace_ui.retain(|id, _| listed.contains(id));
                }
            }
            HostUpdate::ProjectWorkspace(snap) => {
                let current = self.with_workspace(|ws| {
                    ws.project_workspace(&snap.project).cloned()
                });
                if let Some(current) = current {
                    events.extend(
                        self.workspace_ui
                            .entry(snap.project.clone())
                            .or_default()
                            .on_snapshot(&current),
                    );
                }
                if snap.dependency_block.is_some()
                    && self.pending_open_fork.as_ref().is_some_and(
                        |(source, project, _)| {
                            *source == Route::Workspace
                                && project.as_ref() == Some(&snap.project)
                        },
                    )
                {
                    self.pending_open_fork = None;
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
                let current = self.with_workspace(|ws| {
                    ws.project_workspace(project).cloned()
                });
                self.workspace_ui
                    .entry(project.clone())
                    .or_default()
                    .on_file_diff(
                        current.as_ref(),
                        repo.clone(),
                        path.clone(),
                        diff_key.clone(),
                        diff.clone(),
                        error.clone(),
                    );
            }
            HostUpdate::ProjectWorkspaceRejected {
                project,
                operation,
                request,
                error,
            } => {
                use heiko_ui_state::project_workspace::WorkspaceOperation;
                if let Some(view) = self.workspace_ui.get_mut(project) {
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
                if matches!(operation, WorkspaceOperation::Extract)
                    && self.pending_open_fork.as_ref().is_some_and(
                        |(source, active_project, id)| {
                            *source == Route::Workspace
                                && active_project.as_ref() == Some(project)
                                && id == request
                        },
                    )
                {
                    self.pending_open_fork = None;
                }
            }
            HostUpdate::Steered { run, text, request } => {
                self.acknowledge_steered(
                    run.0.as_ref(),
                    text,
                    request.as_deref(),
                );
            }
            HostUpdate::Resumed { run, prompt, .. } => {
                self.resolve_resumed_steers(run.0.as_ref(), prompt);
            }
            HostUpdate::SayFinished {
                run,
                request,
                error,
            } => {
                self.finish_steer(run.0.as_ref(), request, error.as_deref());
            }
            HostUpdate::Event(event) => self.apply_steering_event(event),
            HostUpdate::RepositoryFinished { scope, error } => {
                self.repository_operations.finish(scope, error.as_deref());
            }
            HostUpdate::Alert { title, message } => {
                if title == "Could not fork from the sibling run"
                    && self.pending_open_fork.as_ref().is_some_and(
                        |(source, _, _)| *source == Route::Workspace,
                    )
                {
                    self.pending_open_fork = None;
                }
                if self.with_workspace(|ws| ws.route() == &Route::Models) {
                    self.models_page_error = match title.as_str() {
                        heiko_ui_state::models::SELECTION_UNAVAILABLE => {
                            Some(heiko_ui_state::models::SELECTION_UNAVAILABLE)
                        }
                        heiko_ui_state::models::SAVE_FAILED => {
                            Some(heiko_ui_state::models::SAVE_FAILED)
                        }
                        _ => self.models_page_error,
                    };
                }
                self.run_alert = self.active_run_id().map(|run| RunAlert {
                    run,
                    title: title.clone(),
                    message: message.clone(),
                });
            }
            HostUpdate::LaunchFailed { request, error } => {
                if let Some(intent) = self
                    .forks
                    .values_mut()
                    .find(|intent| &intent.request == request)
                {
                    intent.error = Some(error.clone());
                    if self
                        .pending_open_fork
                        .as_ref()
                        .is_some_and(|(_, _, id)| id == request)
                    {
                        self.pending_open_fork = None;
                    }
                }
            }
            HostUpdate::Run(view) => {
                if let Some(request) = view.fork_request.as_ref() {
                    self.forks.retain(|_, intent| &intent.request != request);
                    for view_state in self.workspace_ui.values_mut() {
                        if view_state.on_extracted_run(
                            &view.id,
                            &view.title,
                            Some(request),
                        ) {
                            break;
                        }
                    }
                }
                if self.pending_open_fork.as_ref().is_some_and(
                    |(source, project, id)| {
                        view.fork_request.as_ref() == Some(id)
                            && self.with_workspace(|ws| {
                                matches_fork_scope(ws, source, project)
                            })
                    },
                ) {
                    self.pending_open_fork = None;
                    self.navigate_workspace(Route::Run(view.id.clone()));
                }
            }
            _ => {}
        }
        self.observe_ship_update(update);
        self.pending_workspace_events.extend(events);
        self.reconcile_workspace();
        if let HostUpdate::ProjectCreationFinished { request, project } = update
        {
            self.finish_project_picker(request, project.as_ref());
        }
        crate::plugins::update_active_plugin_page(self, update);
        derived
    }

    /// Applies one streamed [`RunEvent`] to the underlying
    /// [`HeadlessWorkspace`], returning what applying it derived for phones.
    /// A `close_run` it produces goes to the host, as `heiko serve` sends it.
    pub fn apply_run_event(
        &mut self,
        event: &RunEvent,
        now_nanos: u64,
    ) -> Vec<HostUpdate> {
        let applied = self.lock_workspace().apply_streamed(event, now_nanos);
        self.pending_workspace_events.extend(applied.close_run);
        self.apply_steering_event(event);
        self.reconcile_workspace();
        applied.mirror_updates
    }

    fn clear_transient_plugin_ui(&mut self) {
        self.transient_plugin_ui.clear();
        self.transient_plugin_settings.clear();
    }

    /// Reconciles local UI controllers and `TextEdit` fields against
    /// [`HeadlessWorkspace`].
    fn reconcile_workspace(&mut self) {
        let ws_arc = Arc::clone(&self.workspace);
        let ws = ws_arc
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let setup = match ws.route() {
            Route::Setup(step) => Some(*step),
            _ => None,
        };
        if setup != self.setup_route {
            self.setup_route = setup;
            self.setup_revision += 1;
            self.plugin_inputs
                .retain(|key, _| !crate::shell::is_setup_input(key));
        }
        let pair_scope = match ws.route() {
            Route::Pair(step) => Some((
                *step,
                ws.pairing.progress(),
                ws.pairing.computer.clone(),
            )),
            _ => None,
        };
        if self.pair_scope != pair_scope {
            self.pair_scope = pair_scope;
            self.pair_revision += 1;
        }
        if !matches!(
            ws.route(),
            Route::Pair(heiko_ui_state::pairing::PairStep::Address)
        ) {
            self.pair_code.clear();
        }
        self.repository_operations
            .reconcile(&ws.synced.catalog, ws.route());
        if ws.route() != &Route::Repositories {
            self.repository_focus = None;
        }
        if ws.route() != &Route::Models {
            self.models_page_error = None;
        }
        self.client_editors.reconcile(&ws.synced.crdt);
        if self.pending_open_fork.as_ref().is_some_and(
            |(source, project, _)| !matches_fork_scope(&ws, source, project),
        ) {
            self.pending_open_fork = None;
        }
        if self.transient_plugin_scope.as_ref().is_some_and(
            |(route, project)| {
                route != ws.route() || *project != ws.active_project_id()
            },
        ) {
            self.clear_transient_plugin_ui();
            self.page_plugin_ui.clear();
            self.transient_plugin_scope = None;
        } else {
            self.transient_plugin_settings.retain(|plugin, settings| {
                let unchanged = settings.as_ref()
                    == ws.synced.catalog.settings_in(plugin, None);
                if !unchanged {
                    self.transient_plugin_ui.remove(plugin);
                }
                unchanged
            });
        }
        self.route = ShellRoute::from_workspace_route(ws.route());
        self.selected_project = ws.project.as_ref().map(|p| p.0.clone());
        if self.repo_row_menu.as_ref().is_some_and(|id| {
            !ws.synced.catalog.listed().any(|repo| &repo.id == id)
        }) {
            self.repo_row_menu = None;
        }
        let default_choice = ws
            .synced
            .catalog
            .models
            .default_for(default_agent(&ws.synced.catalog));
        self.selected_effort = match default_choice.effort {
            Effort::Auto => Effort::Medium,
            effort => effort,
        };
        self.selected_speed = default_choice.speed;
        self.cancelling_runs.retain(|run_id| {
            ws.synced
                .runs
                .iter()
                .any(|r| r.id.0.as_ref() == run_id && r.status.is_live())
        });
        self.project_composer_from_workspace(
            ws.composer_draft_key(),
            ws.fields.composer.text(),
        );
        self.setup_project_name
            .pull_from_workspace(ws.fields.project_name.text().to_owned());
        self.setup_repo_filter
            .pull_from_workspace(ws.fields.repo_filter.text().to_owned());
        self.setup_first_task
            .pull_from_workspace(ws.fields.first_task.text().to_owned());
        self.ship_requests.retain(|run, flow| {
            if let Some(pr) = ws.synced.pull_requests.get(run) {
                if pr.is_open() {
                    flow.edits.clear();
                    if matches!(
                        flow.pending,
                        Some(ShipPending::Writing | ShipPending::Opening)
                    ) {
                        flow.pending = None;
                        flow.error = None;
                    }
                }
                if pr.all_merged()
                    && matches!(flow.pending, Some(ShipPending::Merging))
                {
                    flow.pending = None;
                    flow.error = None;
                }
            }
            *flow != ShipRequest::default()
        });
        self.pr_inputs.retain(|(run, repo), input| {
            let Some((title, body)) =
                crate::shell::luau_root::ui_state::review::pull_request_text(
                    &ws,
                    &self.ship_requests,
                    run,
                    repo,
                )
            else {
                return false;
            };
            if input.title.text != title {
                input.title = TextEdit::new(title);
            }
            if input.body.text != body {
                input.body = TextEdit::new(body);
            }
            true
        });
        self.pair_address
            .pull_from_workspace(ws.fields.pair_address.text().to_owned());
        let commit_title = ws
            .active_project_id()
            .and_then(|proj_id| {
                self.workspace_ui
                    .get(&proj_id)
                    .map(|v| v.commit_title.clone())
            })
            .unwrap_or_default();
        self.workspace_commit_title
            .pull_from_workspace(commit_title);
        for (field_key, (plugin, key)) in &self.synced_plugin_inputs {
            if let Some(edit) = self.plugin_inputs.get_mut(field_key) {
                let projected = ws
                    .synced
                    .ui_state
                    .of(plugin)
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if edit.text != projected {
                    merge_remote_text(edit, projected.to_owned());
                }
            }
        }
        drop(ws);
        self.sync_agent_form();
        self.reconcile_secret_entry();
        crate::shell::reconcile_account_slices(self);
    }

    /// Returns the debug representation of the active workspace [`Route`],
    /// matching GPUI's `format!("{:?}", ws.route())`.
    pub fn route_debug(&self) -> String {
        self.with_workspace(|ws| format!("{:?}", ws.route()))
    }

    /// Inspects the ordered queue without consuming any interaction or fetch.
    pub fn peek_workspace_events(&self) -> Vec<WorkspaceEvent> {
        let mut events = self.pending_workspace_events.clone();
        if let Ok(fetches) = self.pending_fetches.lock() {
            events.extend(fetches.iter().cloned().map(plugin_fetch_event));
        }
        events
    }

    /// Marks this shell as a remote phone shell, starting offline until connected.
    pub fn use_remote_shell(&mut self) {
        self.remote_connection.get_or_insert(false);
    }

    /// Updates whether the remote phone shell is currently connected to its host.
    pub fn set_remote_connection(&mut self, connected: bool) {
        if let Some(remote) = &mut self.remote_connection {
            *remote = connected;
        }
    }

    pub(crate) fn remote_connection(&self) -> Option<bool> {
        self.remote_connection
    }

    /// Drains pending [`WorkspaceEvent`]s produced by the UI.
    pub fn take_workspace_events(&mut self) -> Vec<WorkspaceEvent> {
        let mut events = std::mem::take(&mut self.pending_workspace_events);
        if let Ok(mut fetches) = self.pending_fetches.lock() {
            events.extend(fetches.drain(..).map(plugin_fetch_event));
        }
        events
    }

    /// Queues a host-local [`DesktopAction`] (e.g. open URL, editor, or terminal).
    pub fn push_desktop_action(&mut self, action: DesktopAction) {
        self.desktop_actions.push(action);
    }

    /// Drains queued [`DesktopAction`]s requested by the UI or plugins.
    pub fn take_desktop_actions(&mut self) -> Vec<DesktopAction> {
        std::mem::take(&mut self.desktop_actions)
    }

    /// Drains text strings queued to copy to the system clipboard.
    pub fn take_clipboard(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_clipboard)
    }

    /// Current effective screen width (390px in phone preview, else viewport width).
    pub fn screen_width(&self) -> f32 {
        if self.phone_preview {
            390.0
        } else {
            self.viewport_width
        }
    }

    /// Whether the shell is currently rendering in compact/phone layout.
    pub fn is_compact(&self) -> bool {
        self.phone_preview || self.layout.is_phone()
    }

    /// Left origin `(x, y)` of the phone screen inside the window when
    /// `phone_preview` is active, else `(0.0, 0.0)`.
    pub fn screen_origin(&self) -> (f32, f32) {
        if self.phone_preview {
            let left = ((self.window_size.0 - 390.0) / 2.0).max(0.0);
            let top = ((self.window_size.1 - 844.0) / 2.0).max(0.0);
            (left, top)
        } else {
            (0.0, 0.0)
        }
    }

    /// Toggles whether a tool card `(run_id, call_id)` is expanded.
    pub fn toggle_card(&mut self, run_id: &str, call_id: &str) {
        let key = (run_id.to_owned(), call_id.to_owned());
        if !self.expanded_cards.remove(&key) {
            self.expanded_cards.insert(key);
        }
    }

    /// Records a submitted message until its own host reply arrives.
    fn record_sending_steer(
        &mut self,
        run_id: &str,
        request: String,
        text: String,
        images: Vec<ComposerImage>,
    ) {
        let id = self.next_steer_id;
        self.next_steer_id = self.next_steer_id.saturating_add(1);
        self.pending_steers
            .entry(run_id.to_owned())
            .or_default()
            .push(PendingSteer {
                id,
                text,
                images,
                request: Some(request),
                delivery: SteeringDelivery::Sending,
                error: None,
            });
    }

    fn acknowledge_steered(
        &mut self,
        run_id: &str,
        text: &str,
        request: Option<&str>,
    ) {
        if request.is_some_and(|id| {
            self.settled_steers
                .get(run_id)
                .is_some_and(|settled| settled.contains(id))
        }) {
            return;
        }
        let list = self.pending_steers.entry(run_id.to_owned()).or_default();
        if let Some(entry) = request.and_then(|id| {
            list.iter_mut()
                .find(|entry| entry.request.as_deref() == Some(id))
        }) {
            if entry.delivery == SteeringDelivery::Sending {
                entry.delivery = SteeringDelivery::Queued;
            }
            return;
        }
        let id = self.next_steer_id;
        self.next_steer_id = self.next_steer_id.saturating_add(1);
        list.push(PendingSteer {
            id,
            request: request.map(str::to_owned),
            text: text.to_owned(),
            images: Vec::new(),
            delivery: SteeringDelivery::Queued,
            error: None,
        });
    }

    fn apply_steering_event(&mut self, event: &RunEvent) {
        match event {
            RunEvent::Steered { run, text, request } => {
                if let Some(request) = request {
                    self.finish_steer(run.0.as_ref(), request, None);
                } else {
                    self.consume_legacy_steer(run.0.as_ref(), text);
                }
            }
            RunEvent::RunEnd { run, stop, .. } => {
                self.mark_unread_steers_stopped(run.0.as_ref(), stop);
            }
            _ => {}
        }
    }

    fn consume_legacy_steer(&mut self, run_id: &str, text: &str) {
        let Some(list) = self.pending_steers.get_mut(run_id) else {
            return;
        };
        if let Some(pos) = list.iter().position(|entry| {
            entry.request.is_none()
                && entry.delivery == SteeringDelivery::Queued
                && entry.text == text
        }) {
            list.remove(pos);
        }
        if list.is_empty() {
            self.pending_steers.remove(run_id);
        }
    }

    fn finish_steer(
        &mut self,
        run_id: &str,
        request: &str,
        error: Option<&str>,
    ) {
        if let Some(list) = self.pending_steers.get_mut(run_id)
            && let Some(position) = list
                .iter()
                .position(|entry| entry.request.as_deref() == Some(request))
        {
            if let Some(error) = error {
                let entry = &mut list[position];
                if matches!(
                    entry.delivery,
                    SteeringDelivery::Sending | SteeringDelivery::Queued
                ) {
                    entry.delivery = SteeringDelivery::Failed;
                    entry.error = Some(error.to_owned());
                }
            } else {
                list.remove(position);
            }
            if list.is_empty() {
                self.pending_steers.remove(run_id);
            }
        }
        self.settled_steers
            .entry(run_id.to_owned())
            .or_default()
            .insert(request.to_owned());
    }

    /// Settles queued steering messages when `run_id` stops before reading
    /// them. A cancelled run drops what it did not read (the host clears it),
    /// so those become `Cancelled` and keep their text for recovery. Any other
    /// stop makes the host go on with them as one resumed message, which
    /// shows in the transcript ([`Self::resolve_resumed_steers`]), so they
    /// leave the pending list. `Sending` entries are untouched: the host has
    /// not answered for them yet.
    pub fn mark_unread_steers_stopped(
        &mut self,
        run_id: &str,
        stop: &heiko_agent::event::StopReason,
    ) {
        let Some(list) = self.pending_steers.get_mut(run_id) else {
            return;
        };
        if matches!(stop, heiko_agent::event::StopReason::Cancelled) {
            for entry in list.iter_mut() {
                if entry.delivery == SteeringDelivery::Queued {
                    entry.delivery = SteeringDelivery::Cancelled;
                }
            }
        } else {
            list.retain(|entry| {
                entry.request.is_some()
                    || entry.delivery != SteeringDelivery::Queued
            });
        }
        if list.is_empty() {
            self.pending_steers.remove(run_id);
        }
    }

    /// Removes the in-flight steering messages a `HostUpdate::Resumed` carried
    /// into the transcript: the host goes on with a stopped run on what it
    /// was sent (one message, or its unread messages joined in order).
    pub fn resolve_resumed_steers(&mut self, run_id: &str, prompt: &str) {
        let Some(list) = self.pending_steers.get_mut(run_id) else {
            return;
        };
        let mut rest = prompt;
        list.retain(|entry| {
            if entry.request.is_some()
                || !matches!(
                    entry.delivery,
                    SteeringDelivery::Sending | SteeringDelivery::Queued
                )
            {
                return true;
            }
            match rest.find(entry.text.as_str()) {
                Some(at) => {
                    rest = &rest[at + entry.text.len()..];
                    false
                }
                None => true,
            }
        });
        if list.is_empty() {
            self.pending_steers.remove(run_id);
        }
    }

    /// Restores an undelivered steering message's text back into the composer
    /// and removes the pending entry.
    pub fn recover_pending_steer(&mut self, run_id: &str, steer_id: u64) {
        let recovered = self.pending_steers.get_mut(run_id).and_then(|list| {
            let pos = list.iter().position(|entry| {
                entry.id == steer_id
                    && matches!(
                        entry.delivery,
                        SteeringDelivery::Cancelled | SteeringDelivery::Failed
                    )
            })?;
            Some(list.remove(pos))
        });
        if self.pending_steers.get(run_id).is_some_and(Vec::is_empty) {
            self.pending_steers.remove(run_id);
        }
        if let Some(entry) = recovered {
            if !entry.text.is_empty() {
                let merged = if self.composer.text.trim().is_empty() {
                    entry.text
                } else {
                    format!("{}\n{}", self.composer.text, entry.text)
                };
                self.set_composer_text(merged);
            }
            for image in entry.images {
                self.push_composer_image_to_active_draft(image);
            }
        }
    }

    /// Dismisses a pending/undelivered steering entry without restoring it.
    pub fn dismiss_pending_steer(&mut self, run_id: &str, steer_id: u64) {
        if let Some(list) = self.pending_steers.get_mut(run_id) {
            list.retain(|e| e.id != steer_id);
            if list.is_empty() {
                self.pending_steers.remove(run_id);
            }
        }
    }

    /// Returns the pending steering messages for `run_id`, if any.
    pub fn pending_steers_for(&self, run_id: &str) -> &[PendingSteer] {
        self.pending_steers
            .get(run_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Dismisses the active run alert banner.
    pub fn dismiss_run_alert(&mut self) {
        self.run_alert = None;
    }

    pub(crate) fn keep_composing_on_fork_source(&mut self) {
        if self
            .pending_open_fork
            .as_ref()
            .is_some_and(|(source, _, _)| {
                matches!(source, Route::Run(_))
                    && self.with_workspace(|ws| ws.route() == source)
            })
        {
            self.pending_open_fork = None;
        }
    }

    pub(crate) fn fork_action_status(
        &self,
        source: &str,
    ) -> Option<&'static str> {
        self.forks.get(source).map(|intent| {
            if intent.error.is_some() {
                "Fork failed"
            } else {
                "Forking…"
            }
        })
    }

    fn fork_active_run(&mut self, turn: Option<u32>) {
        let prompt = self.composer.text.trim().to_owned();
        let Some(run) = self.with_workspace(|ws| ws.composer_target_run())
        else {
            return;
        };
        if self.forks.contains_key(run.0.as_ref()) {
            return;
        }
        if !prompt.is_empty() {
            self.clear_composer_draft_in_workspace();
        }
        let draft_key = self.active_draft_key();
        let images = self.take_active_composer_images(draft_key.as_deref());
        let intent = ForkIntent {
            request: uuid::Uuid::new_v4().to_string(),
            turn,
            prompt,
            model: self.active_model_choice(),
            images,
            error: None,
        };
        self.run_alert = None;
        self.send_fork(run, intent);
    }

    fn send_fork(&mut self, run: heiko_agent::tool::RunId, intent: ForkIntent) {
        let request = intent.request.clone();
        self.pending_open_fork =
            Some((Route::Run(run.clone()), None, request.clone()));
        self.pending_workspace_events.push(WorkspaceEvent::Fork {
            run: run.clone(),
            turn: intent.turn,
            request: Some(request),
            prompt: intent.prompt.clone(),
            model: intent.model.clone(),
            images: intent
                .images
                .iter()
                .cloned()
                .map(ComposerImage::into_image_content)
                .collect(),
        });
        self.forks.insert(run.0.to_string(), intent);
    }

    fn take_failed_fork(&mut self, source: &str) -> Option<ForkIntent> {
        if self.forks.get(source)?.error.is_some() {
            return self.forks.remove(source);
        }
        None
    }

    fn is_on_run_route(&self, run_id: &str) -> bool {
        self.with_workspace(|ws| {
            matches!(ws.route(), Route::Run(run) if run.0.as_ref() == run_id)
        })
    }

    pub(crate) fn retry_fork(&mut self, source: &str) {
        if !self.is_on_run_route(source) {
            return;
        }
        if let Some(mut intent) = self.take_failed_fork(source) {
            intent.request = uuid::Uuid::new_v4().to_string();
            intent.error = None;
            self.send_fork(heiko_agent::tool::RunId(source.into()), intent);
            if !self.composer.text.is_empty()
                || self.has_active_composer_images()
            {
                self.keep_composing_on_fork_source();
            }
        }
    }

    pub(crate) fn edit_fork(&mut self, source: &str) {
        if !self.is_on_run_route(source) {
            return;
        }
        if let Some(intent) = self.take_failed_fork(source) {
            if !intent.prompt.is_empty() {
                let mut text = self.composer.text.clone();
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(&intent.prompt);
                self.set_composer_text(text);
            }
            for image in intent.images {
                self.push_composer_image_to_active_draft(image);
            }
        }
    }

    pub(crate) fn dismiss_fork(&mut self, source: &str) {
        self.take_failed_fork(source);
    }

    /// Selects a project in the workspace.
    pub fn select_workspace_project(&mut self, id: &ProjectId) {
        self.update_workspace(|ws| {
            let events = ws.select_project(id);
            ((), events)
        });
    }

    /// Active project ID for project-scoped surfaces such as Workspace.
    pub fn active_workspace_project_id(&self) -> Option<ProjectId> {
        self.with_workspace(resolve_workspace_project_id)
    }

    /// Motivated sidebar indicator for the active project's Workspace entry
    /// (`Conflict` > `Dirty` > `None`, ADR 0078 §6).
    pub fn active_workspace_sidebar_indicator(
        &self,
    ) -> Option<WorkspaceSidebarIndicator> {
        self.with_workspace(|ws| {
            let proj_id = resolve_workspace_project_id(ws)?;
            ws.project_workspace(&proj_id)
                .and_then(|snap| snap.sidebar_indicator())
        })
    }

    /// Speeds for the composer's model, in picker order.
    pub fn composer_speeds(&self) -> impl Iterator<Item = Speed> {
        let offered: Vec<Speed> = self.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let active =
                catalog.models.default_for(default_agent(catalog)).model;
            let option = catalog.models.options.iter().find(|o| o.id == active);
            Speed::ALL
                .into_iter()
                .filter(|speed| {
                    speed.is_standard()
                        || option.is_some_and(|o| o.speeds.contains(speed))
                })
                .collect()
        });
        offered.into_iter()
    }

    fn set_default_model(
        &mut self,
        catalog_provider: Option<&str>,
        build: impl FnOnce(&heiko_ui_state::models::Models, &str) -> ModelChoice,
    ) {
        self.update_workspace(|ws| {
            let agent = default_agent(&ws.synced.catalog).to_owned();
            let choice = build(&ws.synced.catalog.models, &agent);
            if catalog_provider.is_none() {
                ws.synced
                    .catalog
                    .models
                    .settings
                    .set_default(&agent, choice.clone());
            }
            (
                (),
                vec![WorkspaceEvent::SetDefaultModel {
                    agent,
                    choice,
                    catalog_provider: catalog_provider.map(str::to_owned),
                    class_a: None,
                }],
            )
        });
    }

    /// Requests the chosen model through the existing preference write.
    pub(crate) fn request_default_model(
        &mut self,
        model_id: &str,
        catalog_provider: Option<&str>,
    ) {
        self.composer_popover.close();
        self.models_page_error = None;
        let effort = self.selected_effort;
        let speed = self.selected_speed;
        self.set_default_model(catalog_provider, |models, _| {
            models.fit(ModelChoice::new(model_id, effort).with_speed(speed))
        });
    }

    pub(crate) fn toggle_model_selector(&mut self, target: &str) {
        if self.open_model_selector.as_deref() == Some(target) {
            self.open_model_selector = None;
        } else {
            self.open_model_selector = Some(target.to_owned());
        }
    }

    pub(crate) fn request_app_model(
        &mut self,
        choice: heiko_ui_state::models::AppModel,
    ) {
        self.open_model_selector = None;
        self.models_page_error = None;
        self.update_workspace(|ws| {
            ws.synced
                .catalog
                .models
                .settings
                .set_app_model(choice.clone());
            ((), vec![WorkspaceEvent::SetAppModel { choice }])
        });
    }

    pub(crate) fn request_plugin_model(
        &mut self,
        plugin: &str,
        choice: heiko_ui_state::models::PluginModelChoice,
    ) {
        self.open_model_selector = None;
        self.models_page_error = None;
        let plugin = plugin.to_owned();
        self.update_workspace(|ws| {
            ws.synced
                .catalog
                .models
                .settings
                .set_plugin_model(&plugin, choice.clone());
            ((), vec![WorkspaceEvent::SetPluginModel { plugin, choice }])
        });
    }

    pub(crate) fn request_patch_setting(
        &mut self,
        namespace: &str,
        project: Option<&str>,
        patch: serde_json::Value,
        unset: Vec<String>,
    ) {
        let namespace = namespace.trim().to_owned();
        if namespace.is_empty() {
            return;
        }
        let project = project
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        self.update_workspace(|ws| {
            let changed = ws.synced.catalog.models.settings.patch_setting(
                &namespace,
                project.as_deref(),
                &patch,
                &unset,
            );
            if !changed {
                return ((), Vec::new());
            }
            (
                (),
                vec![WorkspaceEvent::PatchSetting {
                    namespace,
                    project,
                    patch: heiko_ui_plugin::PluginValue::from_json(patch),
                    unset,
                }],
            )
        });
    }

    /// Active model, reasoning effort, and generation speed for a turn.
    pub fn active_model_choice(&self) -> ModelChoice {
        let mut choice = self.with_workspace(|ws| {
            let agent = default_agent(&ws.synced.catalog);
            ws.synced.catalog.models.default_for(agent)
        });
        choice.effort = self.selected_effort;
        choice.speed = self.selected_speed;
        choice
    }

    pub(crate) fn dispatch_client_workspace_filter(
        &mut self,
        binding: &heiko_ui_client::workspace_filter::SelectRepository,
    ) -> bool {
        let snap = self.with_workspace(|workspace| {
            if !crate::workspace_view::accepts_client_repository_filter(
                workspace,
                &self.workspace_ui,
                binding,
            ) {
                return None;
            }
            workspace
                .project_workspace(&ProjectId(binding.project.clone()))
                .cloned()
        });
        let Some(snap) = snap else {
            return false;
        };
        let ui = self
            .workspace_ui
            .entry(ProjectId(binding.project.clone()))
            .or_default();
        ui.repo_filter = binding
            .repository
            .clone()
            .filter(|repo| snap.repo_names.contains(repo));
        ui.sanitize(Some(&snap));
        self.observe_workspace_repository_filter(binding.repository.clone());
        true
    }

    pub(crate) fn observe_workspace_repository_filter(
        &mut self,
        repository: Option<String>,
    ) {
        self.observation
            .record(|| ShellEvent::WorkspaceRepositoryFiltered { repository });
    }

    /// Creates a realistic sample workspace for previews, `--snap`, and headless tests.
    pub fn sample() -> Self {
        Self::from_workspace(crate::sample::workspace(), 1440.0)
    }

    /// Applies one [`ShellAction`] through the shell's deterministic reducer.
    pub fn apply(&mut self, action: ShellAction) {
        match action {
            ShellAction::Navigate(target) => {
                self.composer_popover.close();
                let prev = self.route.clone();
                let ws_target = target.to_workspace_route();
                self.navigate_workspace(ws_target);
                if prev != target {
                    self.observation.record(|| ShellEvent::Navigated {
                        from: prev,
                        to: target,
                    });
                }
            }
            ShellAction::GoBack => {
                if !crate::shell::phone_back(self) {
                    self.workspace_back();
                }
            }
            ShellAction::Resize(width) => {
                let clamped = if width.is_finite() {
                    width.max(1.0)
                } else {
                    1.0
                };
                self.viewport_width = clamped;
                let effective =
                    if self.phone_preview { 390.0 } else { clamped };
                let next = ShellLayout::from_width(effective);
                if next != self.layout {
                    self.layout = next;
                    if self
                        .overlay
                        .on_resize(self.phone_preview || next.is_phone())
                    {
                        self.observation.record(|| {
                            ShellEvent::PhoneDrawerChanged { open: false }
                        });
                    }
                    if next.allows_inspector() && self.overlay.close_inspector()
                    {
                        self.observation.record(|| {
                            ShellEvent::InspectorChanged { open: false }
                        });
                    }
                    self.observation.record(|| ShellEvent::Resized {
                        width: clamped.round() as u32,
                        layout: next,
                    });
                }
            }
            ShellAction::TogglePhoneDrawer => {
                if let Some(open) =
                    self.overlay.toggle_phone_drawer(self.is_compact())
                {
                    self.observation
                        .record(|| ShellEvent::PhoneDrawerChanged { open });
                }
            }
            ShellAction::ToggleInspector => {
                if self.layout.allows_inspector() {
                    self.inspector_open = !self.inspector_open;
                    self.observation.record(|| ShellEvent::InspectorChanged {
                        open: self.inspector_open,
                    });
                } else {
                    let open = self.overlay.toggle_inspector();
                    self.observation
                        .record(|| ShellEvent::InspectorChanged { open });
                }
            }
            ShellAction::OpenSearch => {
                let was_drawer = self.overlay.is_phone_drawer();
                if self.overlay.open_search() {
                    if was_drawer {
                        self.observation.record(|| {
                            ShellEvent::PhoneDrawerChanged { open: false }
                        });
                    }
                    self.search_input.clear();
                    self.search_revision = self.search_revision.wrapping_add(1);
                    self.observation
                        .record(|| ShellEvent::SearchChanged { open: true });
                }
            }
            ShellAction::CloseSearch => {
                if self.overlay.close_search() {
                    self.observation
                        .record(|| ShellEvent::SearchChanged { open: false });
                }
            }
            ShellAction::ToggleSearch => {
                if self.overlay.is_search() {
                    self.apply(ShellAction::CloseSearch);
                } else {
                    self.apply(ShellAction::OpenSearch);
                }
            }
            ShellAction::ToggleComposerPopover(target) => {
                if target != ComposerPopover::Slash
                    || self.composer_popover == ComposerPopover::Slash
                {
                    let was_slash =
                        self.composer_popover == ComposerPopover::Slash;
                    self.dismiss_slash_suggestions();
                    if target == ComposerPopover::Slash && was_slash {
                        return;
                    }
                }
                self.composer_popover.toggle(target);
            }
            ShellAction::DismissTopOverlay => match self.overlay.dismiss() {
                Some(ShellOverlay::Search) => {
                    self.observation
                        .record(|| ShellEvent::SearchChanged { open: false });
                }
                Some(ShellOverlay::PhoneDrawer) => {
                    self.observation.record(|| {
                        ShellEvent::PhoneDrawerChanged { open: false }
                    });
                }
                Some(ShellOverlay::Inspector) => {
                    self.observation.record(|| ShellEvent::InspectorChanged {
                        open: false,
                    });
                }
                None | Some(ShellOverlay::None) => {
                    if !self.transient_plugin_ui.is_empty() {
                        self.clear_transient_plugin_ui();
                    } else if !self.dismiss_slash_suggestions()
                        && !self.composer_popover.close()
                    {
                        self.apply(ShellAction::GoBack);
                    }
                }
            },
            ShellAction::SelectProject(project_id) => {
                self.update_workspace(|ws| {
                    let events =
                        ws.select_project(&ProjectId::from(project_id.clone()));
                    ((), events)
                });
                self.observation
                    .record(|| ShellEvent::ProjectSelected { project_id });
            }
            ShellAction::SubmitPrompt => {
                let prompt = self.composer.text.trim().to_owned();
                let draft_key = self.active_draft_key();
                if prompt.is_empty() && !self.has_active_composer_images() {
                    return;
                }
                self.keep_composing_on_fork_source();
                if let Some(rest) = prompt.strip_prefix('/') {
                    let command = rest
                        .split(char::is_whitespace)
                        .next()
                        .unwrap_or_default();
                    let name = format!("/{command}");
                    if self.consume_builtin_slash_command(&name) {
                        return;
                    }
                }
                let (target_run, target_available) =
                    self.with_workspace(|ws| {
                        let target = ws.composer_target_run();
                        let available = match target.as_ref() {
                            Some(id) => ws.synced.runs.iter().any(|run| {
                                &run.id == id && run.ending.is_none()
                            }),
                            None => {
                                matches!(ws.route(), Route::NewRun)
                                    && ws.active_project_id().is_some()
                            }
                        };
                        (target, available)
                    });
                if !target_available {
                    return;
                }
                self.clear_composer_draft_in_workspace();
                let attached_images =
                    self.take_active_composer_images(draft_key.as_deref());
                let model_choice = self.active_model_choice();
                let wire_images = attached_images
                    .iter()
                    .cloned()
                    .map(ComposerImage::into_image_content)
                    .collect();
                if let Some(run) = target_run {
                    let answer_target = self
                        .with_workspace(|ws| {
                            ws.synced
                                .runs
                                .iter()
                                .find(|r| r.id == run)
                                .map(|r| r.info())
                        })
                        .and_then(|info| {
                            let at =
                                heiko_ui_plugin::points::AtRun { run: info };
                            crate::plugins::contributions_by(
                                self,
                                heiko_ui_plugin::points::COMPOSER_ANSWER,
                                &at,
                            )
                            .into_iter()
                            .next()
                        });
                    if let Some((plugin, answer)) = answer_target {
                        let mut args = match answer.args {
                            serde_json::Value::Object(map) => map,
                            _ => serde_json::Map::new(),
                        };
                        args.insert(
                            "text".to_owned(),
                            serde_json::Value::String(prompt.clone()),
                        );
                        let origin = heiko_ui_state::plugins::Origin {
                            run: Some(run),
                            params: Default::default(),
                        };
                        crate::plugins::dispatch_plugin_action(
                            self,
                            plugin,
                            &answer.action,
                            &serde_json::Value::Object(args),
                            &origin,
                        );
                    } else {
                        let request = uuid::Uuid::new_v4().to_string();
                        self.record_sending_steer(
                            run.0.as_ref(),
                            request.clone(),
                            prompt.clone(),
                            attached_images,
                        );
                        self.pending_workspace_events.push(
                            WorkspaceEvent::Say {
                                run,
                                text: prompt.clone(),
                                model: model_choice,
                                images: wire_images,
                                request: Some(request),
                                class_a: None,
                            },
                        );
                    }
                } else {
                    let now = heiko_ui_state::class_a::now_nanos();
                    self.update_workspace(|ws| {
                        let events = ws.launch_new_run(
                            prompt.clone(),
                            wire_images,
                            model_choice,
                            now,
                        );
                        ((), events)
                    });
                }
                self.composer_popover.close();
                self.observation.record(|| ShellEvent::PromptSubmitted {
                    route: self.route.clone(),
                    prompt,
                });
            }
            ShellAction::SaveForLater => self.save_composer_for_later(),
            ShellAction::AttachComposerImage(image) => {
                self.keep_composing_on_fork_source();
                self.push_composer_image_to_active_draft(image);
            }
            ShellAction::RemoveComposerImage(idx) => {
                let draft_key = self.active_draft_key();
                let draft_len = draft_key
                    .as_deref()
                    .map(|key| self.draft_media.attachments_for(key).len())
                    .unwrap_or(0);
                let removed = if idx < draft_len {
                    draft_key
                        .as_deref()
                        .is_some_and(|key| self.draft_media.remove_at(key, idx))
                } else {
                    let legacy_idx = idx - draft_len;
                    if legacy_idx < self.composer_images.len() {
                        self.composer_images.remove(legacy_idx);
                        true
                    } else {
                        false
                    }
                };
                if removed {
                    self.keep_composing_on_fork_source();
                }
            }
            ShellAction::ApplySlashCommand(cmd) => {
                self.dismiss_slash_suggestions();
                if !self.consume_builtin_slash_command(&cmd) {
                    self.set_composer_text(format!("{cmd} "));
                }
            }
            ShellAction::StopActiveRun => {
                if !self.can_cancel_active_run()
                    || self.is_cancelling_active_run()
                {
                    return;
                }
                if let Route::Run(run) =
                    self.with_workspace(|ws| ws.route().clone())
                {
                    self.stop_run(&run);
                }
            }
            ShellAction::ForkActiveRun => {
                self.fork_active_run(None);
            }
            ShellAction::ForkActiveRunAt(turn) => {
                self.fork_active_run(Some(turn));
            }
            ShellAction::ActivateModel(model_id) => {
                self.request_default_model(&model_id, None);
            }
            ShellAction::SetEffort(effort) => {
                self.selected_effort = effort;
                self.composer_popover.close();
                self.set_default_model(None, |models, agent| {
                    let mut choice = models.default_for(agent);
                    choice.effort = effort;
                    choice
                });
            }
            ShellAction::SetSpeed(speed) => {
                self.composer_popover.close();
                if !self.composer_speeds().any(|offered| offered == speed) {
                    return;
                }
                self.selected_speed = speed;
                self.set_default_model(None, |models, agent| {
                    models.default_for(agent).with_speed(speed)
                });
            }
            ShellAction::SelectIssue(issue) => {
                self.update_workspace(|ws| {
                    ws.select_new_run_issue(issue);
                    ((), Vec::new())
                });
                self.composer_popover.close();
            }
            ShellAction::TogglePlugin(plugin_name) => {
                let Some(currently_enabled) = self.with_workspace(|ws| {
                    crate::plugins::luau_plugin_enabled(
                        &ws.synced.catalog,
                        &plugin_name,
                    )
                }) else {
                    return;
                };
                let enabled = !currently_enabled;
                let name = plugin_name;
                self.update_workspace(|ws| {
                    crate::plugins::set_luau_plugin_enabled_optimistic(
                        &mut ws.synced.catalog,
                        &name,
                        enabled,
                    );
                    ((), Vec::new())
                });
                if heiko_ui_state::plugins::registry()
                    .get("heiko-luau-plugins")
                    .is_some()
                {
                    crate::plugins::dispatch_plugin_action(
                        self,
                        "heiko-luau-plugins",
                        "set-enabled",
                        &serde_json::json!({
                            "plugin": name,
                            "enabled": enabled,
                        }),
                        &heiko_ui_state::plugins::Origin::default(),
                    );
                } else {
                    self.pending_workspace_events.push(
                        WorkspaceEvent::PluginAct {
                            plugin: "heiko-luau-plugins".to_owned(),
                            action: serde_json::json!({
                                "act": "set_enabled",
                                "plugin": name,
                                "enabled": enabled,
                            }),
                            asker: None,
                            setup_scope: None,
                            request: None,
                        },
                    );
                }
            }
            ShellAction::ToggleRunTree(id) => {
                if !self.collapsed_run_trees.remove(&id) {
                    self.collapsed_run_trees.insert(id);
                }
            }
            ShellAction::ToggleInspectorEvents => {
                self.inspector_events_open = !self.inspector_events_open;
            }
            ShellAction::SelectInboxItem(item_id) => {
                let done = self.is_inbox_done_tab();
                self.navigate_workspace(Route::Inbox {
                    done,
                    item: Some(item_id),
                });
            }
            ShellAction::SetInboxDone(done) => {
                self.navigate_workspace(Route::Inbox { done, item: None });
            }
        }
    }

    /// Whether the inspector panel (Desktop embedded) or inspector drawer
    /// (Narrow/Phone overlay) is currently visible.
    pub const fn inspector_visible(&self) -> bool {
        if self.layout.allows_inspector() {
            self.inspector_open
        } else {
            self.overlay.is_inspector()
        }
    }

    /// Selects a plugin-contributed inspector tab by its visible title and
    /// opens the inspector panel on the active run.
    pub fn select_inspector_tab(&mut self, title: &str) {
        let Some(run) =
            self.with_workspace(|ws| ws.selected_client_run().run().cloned())
        else {
            return;
        };
        if let Some((id, _, _, _)) =
            crate::shell::luau_root::ui_state::run::inspector_tab_ids(
                self, &run,
            )
            .into_iter()
            .find(|(_, tab_title, _, _)| tab_title == title)
        {
            self.inspector_open = true;
            self.inspector_selected = Some((run.id, id));
        }
    }

    /// The run id when the active route is a `Run` screen.
    pub fn active_run_id(&self) -> Option<RunId> {
        self.with_workspace(|ws| match ws.route() {
            Route::Run(id) => Some(id.0.to_string()),
            _ => None,
        })
    }

    /// Whether the active run can currently be cancelled.
    pub fn can_cancel_active_run(&self) -> bool {
        self.with_workspace(|ws| {
            let Route::Run(id) = ws.route() else {
                return false;
            };
            ws.synced
                .runs
                .iter()
                .find(|r| &r.id == id)
                .is_some_and(|r| r.status.is_live())
        })
    }

    /// Requests a stop once for a live run, from any shell control.
    pub(crate) fn stop_run(&mut self, run: &heiko_agent::tool::RunId) {
        let live = self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .any(|view| view.id == *run && view.status.is_live())
        });
        if live && self.cancelling_runs.insert(run.0.to_string()) {
            self.pending_workspace_events
                .push(WorkspaceEvent::Cancel { run: run.clone() });
        }
    }

    /// Whether a `Cancel` request is currently in flight for the active run.
    pub fn is_cancelling_active_run(&self) -> bool {
        self.active_run_id()
            .is_some_and(|id| self.cancelling_runs.contains(&id))
    }

    /// Whether the phone navigation drawer is currently visible.
    pub const fn phone_drawer_visible(&self) -> bool {
        self.overlay.is_phone_drawer()
            && (self.phone_preview || self.layout.is_phone())
    }

    /// Whether the Inbox is currently on the Done tab.
    pub fn is_inbox_done_tab(&self) -> bool {
        self.with_workspace(|ws| {
            matches!(ws.route(), Route::Inbox { done: true, .. })
        })
    }

    /// Waiting run items in the Inbox computed directly from [`HeadlessWorkspace`].
    pub(crate) fn waiting_inbox_runs(&self) -> Vec<WaitingInboxRun> {
        self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .filter(|run| ws.run_in_inbox(run))
                .map(|run| {
                    let attention = run_attention(run);
                    let unread = ws.unread(run);
                    WaitingInboxRun {
                        id: format!("inbox-{}", run.id.0),
                        run_id: run.id.0.to_string(),
                        title: run.title.clone(),
                        summary: attention_summary(&attention, unread),
                        display: RunDisplay::of(run),
                    }
                })
                .collect()
        })
    }

    /// Project-scoped plugin items waiting in `points::INBOX`.
    pub fn plugin_inbox_items(
        &self,
    ) -> Vec<(&'static str, heiko_ui_plugin::points::InboxItem)> {
        let Some(proj_id) = self.active_workspace_project_id() else {
            return Vec::new();
        };
        let at = heiko_ui_plugin::points::AtProject { project: proj_id };
        crate::plugins::contributions_by(
            self,
            heiko_ui_plugin::points::INBOX,
            &at,
        )
    }

    /// Records a resolved Inbox item (e.g. after clicking a plugin approval)
    /// so it appears under Done once it leaves Waiting.
    pub fn record_resolved_inbox(&mut self, item: ResolvedInboxItem) {
        self.resolved_inbox
            .retain(|existing| existing.id != item.id);
        self.resolved_inbox.insert(0, item);
    }

    /// Resolved items shown on the Inbox Done tab for the active project.
    pub fn done_inbox_entries(&self) -> Vec<ResolvedInboxItem> {
        self.done_inbox_entries_with(&self.plugin_inbox_items())
    }

    pub(crate) fn done_inbox_entries_with(
        &self,
        plugin_items: &[(&'static str, heiko_ui_plugin::points::InboxItem)],
    ) -> Vec<ResolvedInboxItem> {
        let active_proj = self
            .active_workspace_project_id()
            .map(|p| p.0)
            .or_else(|| self.selected_project.clone());
        let active_plugin_ids: HashSet<String> = plugin_items
            .iter()
            .map(|(plugin, item)| inbox_plugin_resolution_id(plugin, &item.id))
            .collect();

        let matches_project = |project_id: &str| {
            active_proj
                .as_deref()
                .is_none_or(|proj| project_id.is_empty() || project_id == proj)
        };

        let mut entries = Vec::new();
        let mut seen_ids = HashSet::new();

        for item in &self.resolved_inbox {
            if active_plugin_ids.contains(item.id.as_str())
                || !matches_project(&item.project_id)
            {
                continue;
            }
            if seen_ids.insert(item.id.clone()) {
                entries.push(item.clone());
            }
        }

        let done_runs: Vec<ResolvedInboxItem> = self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .filter(|run| {
                    !ws.run_in_inbox(run) && ws.run_in_inbox_done(run)
                })
                .map(|run| {
                    let attention = run_attention(run);
                    ResolvedInboxItem {
                        id: format!("inbox-done-{}", run.id.0),
                        project_id: ws.project_of(run).0,
                        run_id: Some(run.id.0.to_string()),
                        title: run.title.clone(),
                        summary: attention_summary(&attention, 0),
                        resolution: RunDisplay::of(run).word().to_owned(),
                    }
                })
                .collect()
        });
        for item in done_runs {
            if !matches_project(&item.project_id) {
                continue;
            }
            if seen_ids.insert(item.id.clone()) {
                entries.push(item);
            }
        }

        entries
    }

    /// Number of items currently requiring attention in the active project's
    /// Inbox (waiting runs plus project-scoped plugin inbox items).
    pub fn attention_count(&self) -> usize {
        let waiting_runs = self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .filter(|run| ws.run_in_inbox(run))
                .count()
        });
        waiting_runs + self.plugin_inbox_items().len()
    }

    /// The inbox item currently shown in the desktop preview pane, resolved
    /// from [`HeadlessWorkspace::inbox_preview_run`].
    pub(crate) fn inbox_preview_run_entry(&self) -> Option<WaitingInboxRun> {
        if self.is_inbox_done_tab() {
            return None;
        }
        self.with_workspace(|ws| {
            let run_id = ws.inbox_preview_run()?;
            let run = ws
                .synced
                .runs
                .iter()
                .find(|run| run.id == run_id && ws.run_in_inbox(run))?;
            let attention = run_attention(run);
            let unread = ws.unread(run);
            Some(WaitingInboxRun {
                id: format!("inbox-{}", run.id.0),
                run_id: run.id.0.to_string(),
                title: run.title.clone(),
                summary: attention_summary(&attention, unread),
                display: RunDisplay::of(run),
            })
        })
    }

    /// The resolved Done item currently shown in the desktop Done preview pane.
    pub fn done_preview_item(&self) -> Option<ResolvedInboxItem> {
        if !self.is_inbox_done_tab() {
            return None;
        }
        let entries = self.done_inbox_entries();
        let selected_id = {
            self.with_workspace(|ws| match ws.route() {
                Route::Inbox {
                    done: true,
                    item: Some(id),
                } => Some(id.clone()),
                _ => None,
            })
        };
        if let Some(selected) = selected_id {
            return entries.into_iter().find(|entry| entry.id == selected);
        }
        entries.into_iter().next()
    }

    /// Sets the composer text directly (used by slash commands, plugin actions,
    /// and headless tests) and records the edit in the shared draft CRDT.
    pub fn set_composer_text(&mut self, text: impl Into<String>) {
        self.composer.replace_text(text);
        self.composer_input_changed();
    }

    /// A local edit takes over from the toolbar and can filter a typed command.
    pub(crate) fn composer_input_changed(&mut self) {
        if self.composer_popover == ComposerPopover::Slash {
            self.composer_popover.close();
        }
        self.slash_suggestions_dismissed = false;
        self.sync_composer_edit_to_workspace();
    }

    /// Mirrors a live Rune composer edit into `HeadlessWorkspace`'s
    /// collaborative draft CRDT and queues any causal delta for the host.
    pub fn sync_composer_edit_to_workspace(&mut self) {
        self.sync_composer_edit_to_workspace_at(
            heiko_ui_state::class_a::now_nanos(),
        );
    }

    /// Deterministic-clock variant of [`Self::sync_composer_edit_to_workspace`].
    pub fn sync_composer_edit_to_workspace_at(&mut self, now_nanos: u64) {
        self.keep_composing_on_fork_source();

        let text = self.composer.text.clone();
        self.emit_workspace_event(|ws| {
            ws.fields.composer.set_text(text);
            ws.composer_changed(now_nanos)
        });
    }

    /// Takes the failed launch `request` back into the composer (issue
    /// #101): its prompt after the composer's newer text, its images
    /// after the attached ones, and its issue when none is picked.
    pub fn edit_launch(&mut self, request: &str) {
        let now = heiko_ui_state::class_a::now_nanos();
        let Some(launch) =
            self.update_workspace(|ws| match ws.edit_launch(request, now) {
                Some((launch, event)) => {
                    (Some(launch), event.into_iter().collect())
                }
                None => (None, Vec::new()),
            })
        else {
            return;
        };
        for (n, image) in launch.images.into_iter().enumerate() {
            self.composer_images.push(ComposerImage::from_image_content(
                format!("Image {}", self.composer_images.len() + n + 1),
                image,
            ));
        }
    }

    /// Both Enter and the suggestion list consume built-ins on the source route.
    fn consume_builtin_slash_command(&mut self, command: &str) -> bool {
        match command {
            "/clear" => {
                self.clear_composer_draft_in_workspace();
                self.clear_active_composer_images();
            }
            "/models" => {
                self.clear_composer_draft_in_workspace();
                self.apply(ShellAction::Navigate(ShellRoute::Models));
            }
            _ => return false,
        }
        true
    }

    /// Clears the live Rune composer and emits a causal Class A clear for the
    /// active draft key.
    ///
    /// Consumption is independent of asynchronous send delivery: if the host
    /// later rejects the send (`HostUpdate::Alert`), the consumed draft does
    /// not resurrect; any genuinely newer edit (at a higher HLC on this or
    /// another device) starts a new draft epoch and wins over this clear in
    /// `DraftSlot::join`.
    pub fn clear_composer_draft_in_workspace(&mut self) {
        self.clear_composer_draft_in_workspace_at(
            heiko_ui_state::class_a::now_nanos(),
        );
    }

    /// Deterministic-clock variant of [`Self::clear_composer_draft_in_workspace`].
    pub fn clear_composer_draft_in_workspace_at(&mut self, now_nanos: u64) {
        self.composer.clear();
        self.emit_workspace_event(|ws| ws.clear_composer_draft(now_nanos));
    }

    /// The title and description fields of `repo`'s pull request in
    /// `run`, seeded from the workspace (issue #104).
    pub(crate) fn pr_input(
        &mut self,
        run: &heiko_agent::tool::RunId,
        repo: &str,
    ) -> &mut PrInput {
        let key = (run.clone(), repo.to_owned());
        if !self.pr_inputs.contains_key(&key) {
            let (title, body) =
                self.pull_request_text(run, repo).unwrap_or_default();
            self.pr_inputs.insert(
                key.clone(),
                PrInput {
                    title: TextEdit::new(title),
                    body: TextEdit::new(body),
                },
            );
        }
        self.pr_inputs.get_mut(&key).expect("inserted above")
    }

    /// Clears transient per-run client-side ship requests and unsent edits.
    pub fn clear_ship_requests(&mut self) {
        self.ship_requests.clear();
    }

    /// `repo`'s pull request title and description in `run`, as opening will
    /// send them: the person's edit, else the drafted text.
    pub fn pull_request_text(
        &self,
        run: &heiko_agent::tool::RunId,
        repo: &str,
    ) -> Option<(String, String)> {
        self.with_workspace(|ws| {
            crate::shell::luau_root::ui_state::review::pull_request_text(
                ws,
                &self.ship_requests,
                run,
                repo,
            )
        })
    }

    /// Writes `repo`'s pull request fields in `run` into client ship edits,
    /// which is what opening sends (issue #104).
    pub(crate) fn sync_pr_input(
        &mut self,
        run: &heiko_agent::tool::RunId,
        repo: &str,
    ) {
        let input = self.pr_input(run, repo);
        let (title, body) = (input.title.text.clone(), input.body.text.clone());
        let drafted = self.with_workspace(|ws| {
            let req = self.ship_requests.get(run);
            if !crate::shell::luau_root::ui_state::review::can_edit_pull_request(
                ws, run, req,
            ) {
                return None;
            }
            let pr = ws.synced.pull_requests.get(run)?;
            crate::shell::luau_root::ui_state::review::drafted_text(pr, repo)
                .map(|(t, b)| (t.to_owned(), b.to_owned()))
        });
        let Some((d_title, d_body)) = drafted else {
            return;
        };
        let changed = title != d_title || body != d_body;
        let entry = self.ship_requests.entry(run.clone()).or_default();
        entry.edits.retain(|e| e.repo != repo);
        if changed {
            entry.edits.push(heiko_ui_state::pull_request::PrDraftEdit {
                repo: repo.to_owned(),
                title,
                body,
            });
        }
        if *entry == ShipRequest::default() {
            self.ship_requests.remove(run);
        }
    }

    fn observe_ship_update(&mut self, update: &HostUpdate) {
        use heiko_ui_state::pull_request::PrState;
        let (run, answers, error, clear_edits): (
            &heiko_agent::tool::RunId,
            &[ShipPending],
            Option<String>,
            bool,
        ) = match update {
            HostUpdate::Snapshot(_) => {
                self.ship_requests.clear();
                return;
            }
            HostUpdate::PullRequest { run, pr } => {
                let failed = match &pr.state {
                    PrState::Failed(msg) if !pr.is_open() => Some(msg.clone()),
                    _ => None,
                };
                let answers: &[ShipPending] =
                    if pr.is_open() || failed.is_some() {
                        &[ShipPending::Writing, ShipPending::Opening]
                    } else {
                        &[ShipPending::Writing]
                    };
                (run, answers, failed, pr.is_open())
            }
            HostUpdate::PullRequestState { run, state } => {
                let failed = match state {
                    PrState::Failed(msg) => Some(msg.clone()),
                    _ => None,
                };
                (
                    run,
                    &[ShipPending::Writing, ShipPending::Opening],
                    failed,
                    state.is_open_or_done(),
                )
            }
            HostUpdate::PullRequestMerged { run, .. } => (
                run,
                &[
                    ShipPending::Writing,
                    ShipPending::Opening,
                    ShipPending::Merging,
                ],
                None,
                false,
            ),
            HostUpdate::ShipFailed { run, error } => (
                run,
                &[
                    ShipPending::Writing,
                    ShipPending::Opening,
                    ShipPending::Merging,
                ],
                Some(error.clone()),
                false,
            ),
            _ => return,
        };
        let Some(flow) = self.ship_requests.get_mut(run) else {
            if let Some(error) = error {
                self.ship_requests.insert(
                    run.clone(),
                    ShipRequest {
                        pending: None,
                        error: Some(error),
                        edits: Vec::new(),
                    },
                );
            }
            return;
        };
        if clear_edits {
            flow.edits.clear();
        }
        match flow.pending {
            Some(pending) if answers.contains(&pending) => {
                flow.pending = None;
                flow.error = error;
            }
            Some(_) => {}
            None if error.is_some() => {
                flow.error = error;
            }
            None => {}
        }
        if *flow == ShipRequest::default() {
            self.ship_requests.remove(run);
        }
    }

    /// Mirrors a live non-secret plugin input edit into `HeadlessWorkspace`'s
    /// collaborative draft CRDT and queues any causal delta for the host.
    pub fn sync_plugin_input_to_workspace(&mut self, plugin: &str, key: &str) {
        self.sync_plugin_input_to_workspace_at(
            plugin,
            key,
            heiko_ui_state::class_a::now_nanos(),
        );
    }

    /// Deterministic-clock variant of [`Self::sync_plugin_input_to_workspace`].
    pub fn sync_plugin_input_to_workspace_at(
        &mut self,
        plugin: &str,
        key: &str,
        now_nanos: u64,
    ) {
        let field_key = crate::plugins::plugin_input_key(plugin, key, false);
        self.synced_plugin_inputs
            .entry(field_key.clone())
            .or_insert_with(|| (plugin.to_owned(), key.to_owned()));
        let Some(text) =
            self.plugin_inputs.get(&field_key).map(|e| e.text.clone())
        else {
            return;
        };
        self.emit_workspace_event(|ws| {
            ws.set_plugin_draft(plugin, key, text, now_nanos)
        });
    }

    /// Clears a non-secret plugin input's collaborative draft in
    /// `HeadlessWorkspace` (e.g. on submit when `keep == false`).
    pub fn clear_plugin_input_draft_in_workspace(
        &mut self,
        plugin: &str,
        key: &str,
    ) {
        let now_nanos = heiko_ui_state::class_a::now_nanos();
        self.emit_workspace_event(|ws| {
            ws.set_plugin_draft(plugin, key, String::new(), now_nanos)
        });
    }

    /// Projects workspace composer text into `self.composer` without echoing:
    /// uses `replace_text` when switching draft keys (route/project/preview
    /// change) and `amend_text` for in-place remote merges so the caret is
    /// remapped rather than jumped to the end.
    pub(crate) fn project_composer_from_workspace(
        &mut self,
        key: Option<String>,
        workspace_text: &str,
    ) {
        let key_changed = self.composer_draft_key != key;
        if key_changed {
            self.composer_popover.close();
            self.slash_suggestions_dismissed = false;
        }
        self.composer_draft_key = key;
        if key_changed {
            if self.composer.text != workspace_text
                || self.composer.is_composing()
            {
                self.composer.replace_text(workspace_text.to_owned());
            }
        } else if self.composer.text != workspace_text {
            merge_remote_text(&mut self.composer, workspace_text.to_owned());
        }
    }

    fn save_composer_for_later(&mut self) {
        let Some(key) = self.composer_draft_key.clone() else {
            return;
        };
        let retry = self.composer_saves.get(&key);
        if retry.is_some_and(ComposerSave::pending) {
            return;
        }
        let draft = retry.map(|save| save.draft.clone()).or_else(|| {
            self.with_workspace(|ws| ws.composer_draft_at(&key).cloned())
        });
        let Some(draft) = draft else {
            return;
        };
        let Some(text) = draft
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        let Some(project) = self.with_workspace(|ws| {
            matches!(ws.route(), Route::NewRun)
                .then(|| ws.active_project_id())
                .flatten()
        }) else {
            return;
        };
        let at = heiko_ui_plugin::points::AtProject {
            project: project.clone(),
        };
        let Some((plugin, action)) = crate::plugins::contributions_by(
            self,
            heiko_ui_plugin::points::ISSUES,
            &at,
        )
        .into_iter()
        .find_map(|(plugin, book)| book.save.map(|action| (plugin, action))) else {
            return;
        };
        let mut origin = heiko_ui_state::plugins::Origin::default();
        origin.params.insert("project".to_owned(), project.0);
        let request = crate::plugins::dispatch_tracked_plugin_action(
            self,
            plugin,
            &action,
            &serde_json::json!({"text": text}),
            &origin,
            heiko_ui_client::operation::OperationId::new(),
        )
        .ok()
        .map(|id| id.to_string());
        let error = request
            .is_none()
            .then(|| "The issue save request was not sent.".to_owned());
        self.composer_popover.close();
        self.composer_saves.insert(
            key,
            ComposerSave {
                plugin,
                request,
                draft,
                error,
            },
        );
    }

    fn finish_composer_save(
        &mut self,
        plugin: &str,
        request: &str,
        error: Option<&str>,
    ) {
        let Some(key) = self.composer_saves.iter().find_map(|(key, save)| {
            (save.plugin == plugin && save.request.as_deref() == Some(request))
                .then(|| key.clone())
        }) else {
            return;
        };
        if let Some(error) = error {
            let save =
                self.composer_saves.get_mut(&key).expect("matching save");
            save.request = None;
            save.error = Some(error.to_owned());
        } else {
            let save = self.composer_saves.remove(&key).expect("matching save");
            self.update_workspace(|ws| {
                let event = ws.clear_saved_composer_draft(
                    key,
                    &save.draft,
                    heiko_ui_state::class_a::now_nanos(),
                );
                ((), event.into_iter().collect())
            });
        }
    }

    pub(crate) fn composer_save(&self) -> Option<&ComposerSave> {
        self.composer_saves.get(self.composer_draft_key.as_ref()?)
    }

    pub(crate) fn dismiss_composer_save(&mut self, restore: bool) {
        let Some(key) = self.composer_draft_key.as_ref() else {
            return;
        };
        if self
            .composer_saves
            .get(key)
            .is_none_or(ComposerSave::pending)
        {
            return;
        }
        let save = self.composer_saves.remove(key).expect("failed save");
        if restore && self.composer.text != save.submitted_text() {
            let text = if self.composer.text.is_empty() {
                save.submitted_text().to_owned()
            } else {
                format!("{}\n\n{}", self.composer.text, save.submitted_text())
            };
            self.set_composer_text(text);
        }
    }

    /// Opens a composer for a plugin request from a page that has none.
    pub(crate) fn put_plugin_composer_text(&mut self, mut text: String) {
        let has_composer = {
            self.with_workspace(|ws| {
                ws.composer_draft_key().is_some()
                    && (!self.is_compact()
                        || !matches!(ws.route(), Route::Inbox { .. }))
                    && ws.composer_target_run().is_none_or(|target| {
                        !ws.synced
                            .runs
                            .iter()
                            .any(|run| run.id == target && run.ending.is_some())
                    })
            })
        };
        if !has_composer {
            self.apply(ShellAction::Navigate(ShellRoute::NewRun));
            if self.composer.text.starts_with(&text) {
                text.clone_from(&self.composer.text);
            } else if !self.composer.text.is_empty() && !text.is_empty() {
                if !text.ends_with(char::is_whitespace) {
                    text.push('\n');
                }
                text.push_str(&self.composer.text);
            } else if text.is_empty() {
                text.clone_from(&self.composer.text);
            }
            self.focus_plugin_composer = true;
        }
        self.set_composer_text(text);
    }

    /// Current composer text.
    pub fn composer_text(&self) -> &str {
        &self.composer.text
    }

    /// Whether the active route renders the prompt composer (and no modal
    /// overlay is intercepting input).
    pub fn has_active_composer(&self) -> bool {
        if self.overlay != ShellOverlay::None {
            return false;
        }
        self.with_workspace(|ws| ws.composer_draft_key().is_some())
    }

    /// Attaches any image(s) carried by `content` (image files or raw PNG
    /// bitmap) to the active composer draft via `DraftMediaStore`. Returns
    /// `true` when at least one image was attached so a text-input paste hook
    /// can consume the paste.
    pub fn attach_clipboard_content(
        &mut self,
        content: &rune::ClipboardContent,
    ) -> bool {
        let Some(target) = self.draft_media.capture_paste_target(self) else {
            return false;
        };
        let mut store = std::mem::take(&mut self.draft_media);
        let pasted = store.complete_paste(self, &target, content).is_ok();
        self.draft_media = store;
        if pasted {
            self.keep_composing_on_fork_source();
        }
        pasted
    }

    /// Matches typed command prefixes and lets the toolbar browse all commands.
    pub fn slash_suggestions(&self) -> Vec<&'static BuiltInSlashCommand> {
        if self.composer_popover == ComposerPopover::Slash {
            return SLASH_COMMANDS.iter().collect();
        }
        let trimmed = self.composer.text.trim_start();
        if self.composer_popover.is_open()
            || self.slash_suggestions_dismissed
            || !trimmed.starts_with('/')
            || trimmed.contains(char::is_whitespace)
        {
            return Vec::new();
        }
        let query = trimmed.to_ascii_lowercase();
        SLASH_COMMANDS
            .iter()
            .filter(|cmd| cmd.name.starts_with(&query))
            .collect()
    }

    /// Closes the visible command menu without making a draft edit.
    pub(crate) fn dismiss_slash_suggestions(&mut self) -> bool {
        if self.slash_suggestions().is_empty() {
            return false;
        }
        if self.composer_popover == ComposerPopover::Slash {
            self.composer_popover.close();
        }
        self.slash_suggestions_dismissed = true;
        true
    }

    /// Starts a fresh test observation or releases all captured events.
    pub fn set_event_observation(&mut self, enabled: bool) {
        self.observation.0 = enabled.then(Vec::new);
    }

    /// The events retained by an attached test observer.
    pub fn observed_events(&self) -> &[ShellEvent] {
        self.observation.0.as_deref().unwrap_or_default()
    }

    /// Drains all recorded [`ShellEvent`]s without detaching the observer.
    pub fn take_events(&mut self) -> Vec<ShellEvent> {
        self.observation
            .0
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

fn matches_fork_scope(
    ws: &HeadlessWorkspace,
    source: &Route,
    project: &Option<ProjectId>,
) -> bool {
    ws.route() == source
        && project.as_ref().is_none_or(|project| {
            ws.active_project_id().as_ref() == Some(project)
        })
}

fn plugin_fetch_event(
    (plugin, key, action): (String, String, serde_json::Value),
) -> WorkspaceEvent {
    WorkspaceEvent::PluginFetch {
        plugin,
        key,
        action,
    }
}

/// Merges another replica's edit into a live field without echoing it:
/// carets, selection and an IME composition are remapped across the change
/// (`amend_text`), and the local undo history ends here (#88). The editor's
/// history holds whole-text snapshots, so undoing a step that a remote edit
/// was folded into, or that predates it, would restore text without that
/// edit and delete another replica's typing. Undo covers only what was
/// typed since the last remote edit arrived.
pub(crate) fn merge_remote_text(edit: &mut TextEdit, text: String) {
    edit.amend_text(text);
    edit.clear_history();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_route_roundtrips_with_workspace_route() {
        let shell_routes = [
            ShellRoute::Inbox,
            ShellRoute::Issues,
            ShellRoute::Issue("is-3f2a".into()),
            ShellRoute::Runs,
            ShellRoute::More,
            ShellRoute::NewRun,
            ShellRoute::Run("retry-after".into()),
            ShellRoute::PullRequest("retry-after".into()),
            ShellRoute::Compare {
                main: "retry-after".into(),
                fork: "backoff".into(),
            },
            ShellRoute::Plugin {
                plugin: "heiko-memory".into(),
                page: "notes".into(),
            },
            ShellRoute::History,
            ShellRoute::Models,
            ShellRoute::Plugins,
            ShellRoute::Repositories,
            ShellRoute::Workspace,
            ShellRoute::Active,
            ShellRoute::Setup,
            ShellRoute::Pairing,
        ];
        for sr in &shell_routes {
            let ws_route = sr.to_workspace_route();
            assert_eq!(&ShellRoute::from_workspace_route(&ws_route), sr);
            if *sr != ShellRoute::Inbox {
                assert_ne!(
                    ShellRoute::from_workspace_route(&ws_route),
                    ShellRoute::Inbox,
                    "{ws_route:?} must not collapse onto ShellRoute::Inbox"
                );
            }
        }
    }
}
