//! Pure Rust shell state, responsive layout breakpoints, navigation reducer,
//! and outgoing command queue for Heiko's Rune interface (ADR 0045, ADR 0075).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use heiko_agent::event::RunEvent;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_data::theme::{Accent, NARROW_MAX_PX, PHONE_MAX_PX, ToolKind};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_state::{
    models::{ModelChoice, Speed},
    project_workspace::{ProjectWorkspaceIntent, WorkspaceSidebarIndicator},
    route::Route,
    update::HostUpdate,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::TextEdit;
use serde::{Deserialize, Serialize};

use crate::machines::{ComposerPopover, ShellOverlay, SyncedEdit};

#[derive(Clone)]
pub(crate) enum PicturePreview {
    Loading,
    Ready(rune::Pixels),
    Unavailable,
}

fn picture_preview(bytes: &[u8]) -> Option<rune::Pixels> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(440, 300).into_rgba8();
    Some(rune::Pixels::from_rgba(
        image.width(),
        image.height(),
        image.into_raw(),
    ))
}

/// Maximum depth of the navigation back stack.
pub const MAX_BACK_STACK: usize = 64;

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

    pub const fn has_sidebar(self) -> bool {
        !matches!(self, Self::Phone)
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
    Plan(RunId),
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
        if let Some(id) = trimmed.strip_prefix("plan:") {
            let id = id.trim();
            return (!id.is_empty()).then(|| Self::Plan(id.to_owned()));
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
            Self::Plan(id) => format!("plan:{id}"),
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
            Self::Plan(_) => "Run plan",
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

/// Lifecycle state of a run shown in the sidebar and run header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Waiting,
    Done,
    Failed,
    Stopped,
}

impl RunStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

/// Execution state of one spine step (ADR 0060 / ADR 0074).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpineStepState {
    Running,
    Done,
    Failed,
    Refused,
    WaitsOnYou,
    Stopped,
}

/// One tool call row on a run's vertical spine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpineStep {
    pub index: usize,
    pub kind: ToolKind,
    pub verb: String,
    pub subject: String,
    pub receipt: String,
    pub state: SpineStepState,
}

/// One row in a run's virtualized transcript feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum TranscriptItem {
    User {
        id: String,
        author: String,
        body: String,
    },
    Assistant {
        id: String,
        agent: String,
        body: String,
    },
    Step {
        id: String,
        step: SpineStep,
    },
    Notice {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default)]
        is_error: bool,
    },
}

impl TranscriptItem {
    pub fn id(&self) -> &str {
        match self {
            Self::User { id, .. }
            | Self::Assistant { id, .. }
            | Self::Step { id, .. }
            | Self::Notice { id, .. } => id,
        }
    }
}

/// Summary of a project in the sidebar switcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub repo_count: usize,
    pub active_runs: usize,
}

/// Summary and transcript of one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: RunId,
    #[serde(default)]
    pub parent_id: Option<RunId>,
    pub project_id: String,
    pub title: String,
    pub status: RunStatus,
    pub needs_attention: bool,
    pub model: String,
    pub repository: String,
    pub branch: String,
    pub tokens_used: u64,
    pub token_budget: u64,
    pub transcript: Vec<TranscriptItem>,
}

/// Pending attention item in the Inbox screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItem {
    pub id: String,
    pub run_id: RunId,
    #[serde(default)]
    pub project_id: String,
    pub title: String,
    pub summary: String,
    pub status: RunStatus,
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

/// Model entry shown on the Models screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub context_tokens: u64,
    pub active: bool,
    #[serde(default)]
    pub speeds: Vec<Speed>,
}

/// Plugin entry shown on the Plugins screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginEntry {
    pub name: String,
    pub summary: String,
    pub enabled: bool,
    pub accent: Option<Accent>,
    /// Whether this entry represents an individual Luau plugin managed by
    /// `heiko-luau-plugins` rather than a top-level Rust plugin.
    #[serde(default)]
    pub is_luau: bool,
    /// Optional status note (e.g. `"waiting for you"`, `"tests failing"`,
    /// `"does not load"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_note: Option<String>,
}

#[derive(Clone, Default)]
pub(crate) enum LocalRepoAdd {
    #[default]
    Idle,
    Choosing,
    Adding(String),
    Finished(Result<String, String>),
}

/// Repository entry shown on the Repositories screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoEntry {
    pub id: RepoId,
    pub name: String,
    pub branch: String,
    pub changed_files: usize,
}

/// One slash command suggested by the composer popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: &'static str,
    pub hint: &'static str,
    pub summary: &'static str,
}

/// Built-in slash commands shown when the composer starts with `/`.
pub const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "/goal",
        hint: "/goal --budget 2m",
        summary: "Run until verification passes within a token budget",
    },
    SlashCommand {
        name: "/plan",
        hint: "/plan",
        summary: "Draft a step-by-step plan before editing files",
    },
    SlashCommand {
        name: "/review",
        hint: "/review",
        summary: "Review the current branch changes for defects",
    },
    SlashCommand {
        name: "/models",
        hint: "/models",
        summary: "Open model selection",
    },
    SlashCommand {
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

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

pub(crate) fn resolve_workspace_project_id(
    ws: &HeadlessWorkspace,
) -> Option<ProjectId> {
    ws.active_project_id()
}

/// Outgoing commands queued by the shell for `Host::drive` / `remote::drive`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "command")]
pub enum ShellCommand {
    NewRun {
        project_id: Option<String>,
        prompt: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ComposerImage>,
    },
    SendMessage {
        run_id: RunId,
        prompt: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ComposerImage>,
    },
    StopRun {
        run_id: RunId,
    },
    OpenRoute {
        route: ShellRoute,
    },
    SelectProject {
        project_id: String,
    },
    RunSlashCommand {
        name: String,
        args: String,
    },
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
    request: String,
    turn: Option<u32>,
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
    ClosePhoneDrawer,
    ToggleInspector,
    CloseInspectorDrawer,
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
    ClearComposerImages,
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

/// Serializable projection of [`RuneShellState`] for persistence and JSON inspection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellStateSnapshot {
    pub route: ShellRoute,
    pub layout: ShellLayout,
    pub viewport_width: u32,
    pub back_stack: Vec<ShellRoute>,
    pub phone_drawer_open: bool,
    pub inspector_open: bool,
    pub inspector_visible: bool,
    pub search_open: bool,
    pub search_query: String,
    pub composer_text: String,
    pub selected_project: Option<String>,
    pub pending_commands: usize,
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

/// One pull request's title and description fields (issue #104).
#[derive(Debug, Clone, Default)]
pub(crate) struct PrInput {
    pub(crate) title: TextEdit,
    pub(crate) body: TextEdit,
}

/// Complete Rune shell state (Rune frontend state).
#[derive(Clone)]
pub struct RuneShellState {
    pub(crate) window_root: crate::shell::root::ActiveRoot,
    pub(crate) client_editors: crate::shell::client_fields::LocalEditors,
    pub(crate) packaged_root_recovery: bool,
    pub(crate) phone_native_requested: bool,
    pub(crate) phone_client_opt_in: bool,
    /// Authoritative toolkit-free workspace state (`heiko-ui-state`).
    pub workspace: Arc<Mutex<HeadlessWorkspace>>,
    /// When `true`, views read live state from `workspace` and plugin points
    /// instead of the static sample fields.
    pub workspace_backed: bool,
    /// Outgoing [`WorkspaceEvent`]s produced by UI interactions for `Host::drive`
    /// or `remote::drive` (and inspected by Luau `t.screen` tests).
    pub pending_workspace_events: Vec<WorkspaceEvent>,
    pub(crate) remote_legacy_pages:
        Option<crate::legacy_pages::RemoteLegacyPages>,
    pub(crate) client_pages: BTreeMap<
        (heiko_ui_client::PackageId, heiko_ui_client::ContributionId),
        std::sync::Arc<crate::shell::client_page::Mounted>,
    >,
    pub(crate) legacy_children: crate::shell::legacy_child::Children,
    pub(crate) public_children: crate::shell::client_children::Children,
    pub(crate) desktop_layouts:
        Option<crate::shell::desktop_layout::DesktopLayouts>,
    pub(crate) client_submissions: Vec<crate::shell::client_page::Submission>,
    /// Cached [`heiko_ui_plugin::tree::Node::Fetched`] subtrees keyed by
    /// `(plugin, key)`. `None` means a fetch is currently in flight.
    pub fetched_trees: FetchedTreeCache,
    /// Outgoing `PluginFetch` requests queued during `view()` / `plugin_tree()`.
    pub pending_fetches: Arc<Mutex<Vec<(String, String, serde_json::Value)>>>,
    /// The source run and request ID of the fork to open on completion.
    pending_open_fork: Option<(Route, Option<ProjectId>, String)>,
    pub(crate) forks: HashMap<RunId, ForkIntent>,
    pub(crate) issue_edits: HashMap<
        (&'static str, String, String),
        crate::issues_screen::PendingIssueEdit,
    >,
    pub(crate) transcript_pictures: HashMap<String, PicturePreview>,
    /// Typed desktop host actions requested by the UI or plugins (URLs, editor, terminal, file reveal).
    pub desktop_actions: Vec<DesktopAction>,
    /// Strings requested to copy to the system clipboard (`Request::Copy`).
    pub pending_clipboard: Vec<String>,
    /// Whether the shell renders a centered 390×844 phone preview inside a
    /// desktop window (`--phone` / `app:preview()`).
    pub phone_preview: bool,
    /// Current logical viewport `(width, height)`.
    pub window_size: (f32, f32),
    /// Expanded repository row name on the Repositories screen.
    pub repo_row_menu: Option<RepoId>,
    /// The desktop host can open a repository folder picker.
    pub local_repo_folders_available: bool,
    pub(crate) local_repo_add: LocalRepoAdd,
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
    /// Expanded tool cards `(run_id, call_id)` on run/inbox screens.
    pub expanded_cards: HashSet<(String, String)>,
    /// In-flight or undelivered steering messages keyed by run ID.
    pub pending_steers: HashMap<RunId, Vec<PendingSteer>>,
    next_steer_id: u64,
    settled_steers: HashMap<RunId, HashSet<String>>,
    /// Most recent host alert, shown on the run that was on screen when it
    /// came (a refused fork checkpoint, a message that could not be sent).
    pub run_alert: Option<RunAlert>,
    /// Safe status from the current phone pairing, independent of its layout.
    pub client_operations: BTreeMap<
        heiko_ui_client::operation::OperationId,
        heiko_ui_state::client_operations::Notice,
    >,
    pub client_scope: Option<heiko_ui_state::pairing::ClientScope>,
    pub(crate) client_consent: crate::client_consent::Consent,
    /// Collapsed root branches in the sidebar, shared with the phone drawer.
    pub(crate) collapsed_run_trees: HashSet<RunId>,
    /// Runs for which a `Cancel` request is currently in flight.
    pub cancelling_runs: HashSet<RunId>,
    pub setup_project_name: SyncedEdit,
    pub setup_repo_filter: SyncedEdit,
    pub setup_first_task: SyncedEdit,
    pub workspace_commit_title: SyncedEdit,
    pub model_search: TextEdit,
    pub pair_address: SyncedEdit,
    pub pair_code: SyncedEdit,
    pub phone_name: TextEdit,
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
    composer_draft_key: Option<String>,
    composer_saves: HashMap<String, ComposerSave>,
    pub(crate) focus_plugin_composer: bool,
    pub route: ShellRoute,
    pub layout: ShellLayout,
    pub viewport_width: f32,
    pub back_stack: Vec<ShellRoute>,
    /// Mutually exclusive full-shell overlay (`Search` or `PhoneDrawer`).
    pub overlay: ShellOverlay,
    pub inspector_open: bool,
    pub selected_project: Option<String>,
    pub projects: Vec<ProjectSummary>,
    pub runs: Vec<RunSummary>,
    pub inbox: Vec<InboxItem>,
    pub inbox_done_items: Vec<InboxItem>,
    pub resolved_inbox: Vec<ResolvedInboxItem>,
    pub inbox_done: bool,
    pub selected_inbox_item: Option<String>,
    pub models: Vec<ModelEntry>,
    pub plugins: Vec<PluginEntry>,
    pub repositories: Vec<RepoEntry>,
    pub composer: TextEdit,
    /// Images attached to the active composer draft (via clipboard paste).
    pub composer_images: Vec<ComposerImage>,
    pub search_input: TextEdit,
    /// The search palette's active result (issue #107).
    pub search_cursor: crate::machines::SearchCursor,
    pub commands: Vec<ShellCommand>,
    observation: ShellObservation,
}

impl Default for RuneShellState {
    fn default() -> Self {
        Self::new(1440.0)
    }
}

impl RuneShellState {
    /// Creates an empty shell state sized for `viewport_width`.
    pub fn new(viewport_width: f32) -> Self {
        Self {
            window_root: crate::shell::root::ActiveRoot::Bundled,
            client_editors: Default::default(),
            packaged_root_recovery: false,
            phone_native_requested: false,
            phone_client_opt_in: false,
            workspace: Arc::new(Mutex::new(HeadlessWorkspace::new(
                ReplicaId::from_bytes([1; 16]),
            ))),
            workspace_backed: false,
            pending_workspace_events: Vec::new(),
            remote_legacy_pages: None,
            client_pages: BTreeMap::new(),
            legacy_children: Default::default(),
            public_children: Default::default(),
            desktop_layouts: None,
            client_submissions: Vec::new(),
            fetched_trees: Arc::new(Mutex::new(HashMap::new())),
            pending_fetches: Arc::new(Mutex::new(Vec::new())),
            pending_open_fork: None,
            forks: HashMap::new(),
            issue_edits: HashMap::new(),
            transcript_pictures: HashMap::new(),
            desktop_actions: Vec::new(),
            pending_clipboard: Vec::new(),
            phone_preview: false,
            window_size: (viewport_width, 900.0),
            repo_row_menu: None,
            local_repo_folders_available: true,
            local_repo_add: LocalRepoAdd::default(),
            repos_expanded: false,
            composer_popover: ComposerPopover::Closed,
            slash_suggestions_dismissed: false,
            selected_effort: heiko_ui_state::models::Effort::Medium,
            selected_speed: Speed::Standard,
            inspector_events_open: false,
            expanded_cards: HashSet::new(),
            pending_steers: HashMap::new(),
            next_steer_id: 1,
            settled_steers: HashMap::new(),
            run_alert: None,
            client_operations: BTreeMap::new(),
            client_scope: None,
            client_consent: Default::default(),
            collapsed_run_trees: HashSet::new(),
            cancelling_runs: HashSet::new(),
            setup_project_name: SyncedEdit::default(),
            setup_repo_filter: SyncedEdit::default(),
            setup_first_task: SyncedEdit::default(),
            workspace_commit_title: SyncedEdit::default(),
            model_search: TextEdit::default(),
            pair_address: SyncedEdit::default(),
            pair_code: SyncedEdit::default(),
            phone_name: TextEdit::default(),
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
            back_stack: Vec::new(),
            overlay: ShellOverlay::None,
            inspector_open: true,
            selected_project: None,
            projects: Vec::new(),
            runs: Vec::new(),
            inbox: Vec::new(),
            inbox_done_items: Vec::new(),
            resolved_inbox: Vec::new(),
            inbox_done: false,
            selected_inbox_item: None,
            models: Vec::new(),
            plugins: Vec::new(),
            repositories: Vec::new(),
            composer: TextEdit::default(),
            composer_images: Vec::new(),
            search_input: TextEdit::default(),
            search_cursor: crate::machines::SearchCursor::default(),
            commands: Vec::new(),
            observation: ShellObservation::default(),
        }
    }

    /// Creates a fresh workspace-backed shell state with a random replica ID.
    pub fn new_workspace(viewport_width: f32) -> Self {
        Self::from_workspace(
            HeadlessWorkspace::new(ReplicaId::random()),
            viewport_width,
        )
    }

    /// Creates a workspace-backed shell state from a live [`HeadlessWorkspace`].
    pub fn from_workspace(
        workspace: HeadlessWorkspace,
        viewport_width: f32,
    ) -> Self {
        let mut state = Self::new(viewport_width);
        state.workspace = Arc::new(Mutex::new(workspace));
        state.workspace_backed = true;
        state.sync_from_workspace();
        state
    }

    /// Runs `f` with a read lock on the underlying [`HeadlessWorkspace`].
    pub fn with_workspace<R>(
        &self,
        f: impl FnOnce(&HeadlessWorkspace) -> R,
    ) -> R {
        let ws = self
            .workspace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&ws)
    }

    /// Runs `f` with a write lock on the underlying [`HeadlessWorkspace`] and
    /// collects any [`WorkspaceEvent`]s it returns.
    pub fn update_workspace<R>(
        &mut self,
        f: impl FnOnce(&mut HeadlessWorkspace) -> (R, Vec<WorkspaceEvent>),
    ) -> R {
        let (out, events) = {
            let mut ws = self
                .workspace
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
            self.pair_code
                .push_to_workspace(|v| ws.fields.pair_code.set_text(v));
            if let Some(proj_id) = resolve_workspace_project_id(&ws) {
                self.workspace_commit_title.push_to_workspace(|v| {
                    let _ = ws.project_workspace_intent(
                        proj_id,
                        ProjectWorkspaceIntent::EditCommitTitle(v),
                    );
                });
            }
            f(&mut ws)
        };
        self.pending_workspace_events.extend(events);
        self.sync_from_workspace();
        out
    }

    /// Navigates the underlying [`HeadlessWorkspace`] to `route`.
    pub fn navigate_workspace(&mut self, route: Route) {
        self.workspace_backed = true;
        self.update_workspace(|ws| {
            let events = ws.navigate(route);
            ((), events)
        });
        self.overlay.dismiss();
    }

    /// Switches to a top-level phone [`Tab`](heiko_ui_state::route::Tab),
    /// clearing back history so the tab opens at root.
    pub fn switch_workspace_tab(&mut self, tab: heiko_ui_state::route::Tab) {
        self.workspace_backed = true;
        self.update_workspace(|ws| {
            let events = ws.switch_tab(tab);
            ((), events)
        });
        self.overlay.dismiss();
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
            && matches!(&self.local_repo_add, LocalRepoAdd::Adding(pending) if pending == request)
        {
            self.local_repo_add = LocalRepoAdd::Finished(result.clone());
        }
        self.workspace_backed = true;
        if let HostUpdate::Picture { picture, data, .. } = update
            && let Some(preview) =
                self.transcript_pictures.get_mut(&picture.key)
        {
            *preview = data
                .as_deref()
                .and_then(|data| {
                    (heiko_ui_state::view::Picture::key_for_bytes(data)
                        == picture.key)
                        .then(|| picture_preview(data))
                        .flatten()
                })
                .map_or(PicturePreview::Unavailable, PicturePreview::Ready);
        }
        let (mut events, derived) = {
            let mut ws = self
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.composer_images.is_empty() {
                ws.keep_composing();
            }
            self.setup_first_task
                .push_to_workspace(|v| ws.edit_first_task(v));
            let applied = ws.apply(update, now_nanos);
            (applied.events, applied.mirror_updates)
        };
        // If the forge just signed in during a BeforeRepositories plugin step,
        // advance onboarding to the Repos step automatically.
        if matches!(update, HostUpdate::Catalog(_)) {
            let steps = crate::plugins::plugin_setup_meta(self);
            let forge_events = {
                let mut ws = self
                    .workspace
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if ws.synced.catalog.pull_requests {
                    ws.forge_signed_in(&steps)
                } else {
                    Vec::new()
                }
            };
            events.extend(forge_events);
        }
        if let HostUpdate::PluginReply { plugin, reply, .. } = update {
            crate::plugins::dispatch_plugin_reply(self, plugin, reply.clone());
        }
        if let HostUpdate::PluginActionFinished {
            plugin,
            request,
            error,
        } = update
        {
            self.finish_composer_save(plugin, request, error.as_deref());
            crate::plugins::finish_plugin_save(
                self,
                plugin,
                request,
                error.as_deref(),
            );
            crate::issues_screen::finish_issue_edit(
                self,
                plugin,
                request,
                error.as_deref(),
            );
        }
        if let HostUpdate::PluginFetched { plugin, key, reply } = update
            && self.accepts_legacy_child_fetch(plugin, key)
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
        if let HostUpdate::ProjectWorkspace(snap) = update
            && snap.dependency_block.is_some()
            && self.pending_open_fork.as_ref().is_some_and(
                |(source, project, _)| {
                    *source == Route::Workspace
                        && project.as_ref() == Some(&snap.project)
                },
            )
        {
            self.pending_open_fork = None;
        }
        if let HostUpdate::Alert { title, .. } = update
            && title == "Could not fork from the sibling run"
            && self
                .pending_open_fork
                .as_ref()
                .is_some_and(|(source, _, _)| *source == Route::Workspace)
        {
            self.pending_open_fork = None;
        }
        if let HostUpdate::ProjectWorkspaceRejected {
            project,
            operation:
                heiko_ui_state::project_workspace::WorkspaceOperation::Extract,
            request,
            ..
        } = update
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
        match update {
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
            _ => {}
        }
        if let HostUpdate::Alert { title, message } = update {
            let on_run = self.with_workspace(|ws| match ws.route() {
                Route::Run(run) => Some(run.0.to_string()),
                _ => None,
            });
            self.run_alert = on_run.map(|run| RunAlert {
                run,
                title: title.clone(),
                message: message.clone(),
            });
        }
        if let HostUpdate::LaunchFailed { request, error } = update
            && let Some(intent) = self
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
        if let HostUpdate::Run(view) = update
            && let Some(request) = view.fork_request.as_ref()
        {
            self.forks.retain(|_, intent| &intent.request != request);
        }
        if let HostUpdate::Run(view) = update
            && self.pending_open_fork.as_ref().is_some_and(
                |(source, project, id)| {
                    view.fork_request.as_ref() == Some(id)
                        && self.with_workspace(|ws| {
                            ws.route() == source
                                && project.as_ref().is_none_or(|project| {
                                    resolve_workspace_project_id(ws).as_ref()
                                        == Some(project)
                                })
                        })
                },
            )
        {
            self.pending_open_fork = None;
            self.navigate_workspace(Route::Run(view.id.clone()));
        }
        self.pending_workspace_events.extend(events);
        self.sync_from_workspace();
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
        self.workspace_backed = true;
        let applied = self
            .workspace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .apply_streamed(event, now_nanos);
        self.pending_workspace_events.extend(applied.close_run);
        self.apply_steering_event(event);
        self.sync_from_workspace();
        applied.mirror_updates
    }

    fn clear_transient_plugin_ui(&mut self) {
        self.transient_plugin_ui.clear();
        self.transient_plugin_settings.clear();
    }

    /// Projects [`HeadlessWorkspace`] state into the flat shell summary fields
    /// and syncs `TextEdit` fields.
    pub fn sync_from_workspace(&mut self) {
        if !self.workspace_backed {
            return;
        }
        let ws_arc = Arc::clone(&self.workspace);
        let ws = ws_arc
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.client_consent.observe(ws.client_release());
        self.client_editors.reconcile(&ws.synced.crdt);
        if self.pending_open_fork.as_ref().is_some_and(
            |(source, project, _)| {
                ws.route() != source
                    || project.as_ref().is_some_and(|project| {
                        resolve_workspace_project_id(&ws).as_ref()
                            != Some(project)
                    })
            },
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
        crate::bridge::project_workspace_into_shell(&ws, self);
        self.cancelling_runs.retain(|run_id| {
            ws.synced
                .runs
                .iter()
                .any(|r| r.id.0.as_ref() == run_id && r.status.is_live())
        });
        if let Route::Run(id) = ws.route()
            && let Some(run) = ws.synced.runs.iter().find(|run| &run.id == id)
        {
            for picture in run
                .items
                .iter()
                .filter_map(|item| match item {
                    heiko_ui_state::view::Item::Pictures(pictures) => {
                        Some(pictures)
                    }
                    _ => None,
                })
                .flatten()
            {
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    self.transcript_pictures.entry(picture.key.clone())
                {
                    slot.insert(PicturePreview::Loading);
                    self.pending_workspace_events.push(
                        WorkspaceEvent::Picture {
                            run: id.clone(),
                            picture: picture.clone(),
                        },
                    );
                }
            }
        }
        self.setup_project_name
            .pull_from_workspace(ws.fields.project_name.text().to_owned());
        self.setup_repo_filter
            .pull_from_workspace(ws.fields.repo_filter.text().to_owned());
        self.setup_first_task
            .pull_from_workspace(ws.fields.first_task.text().to_owned());
        self.pr_inputs.retain(|(run, repo), input| {
            let Some((title, body)) = ws.pull_request_text(run, repo) else {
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
        let model_search = ws.fields.model_search.text().to_owned();
        if self.model_search.text != model_search {
            self.model_search = TextEdit::new(model_search);
        }
        self.pair_address
            .pull_from_workspace(ws.fields.pair_address.text().to_owned());
        self.pair_code
            .pull_from_workspace(ws.fields.pair_code.text().to_owned());
        let phone_name = ws.fields.phone_name.text().to_owned();
        if self.phone_name.text != phone_name {
            self.phone_name = TextEdit::new(phone_name);
        }
        let commit_title = resolve_workspace_project_id(&ws)
            .and_then(|proj_id| {
                ws.project_workspace_view(&proj_id)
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
        self.revalidate_desktop_layouts();
        self.refresh_local_project_pages();
    }

    /// Returns the debug representation of the active workspace [`Route`],
    /// matching GPUI's `format!("{:?}", ws.route())`.
    pub fn route_debug(&self) -> String {
        if self.workspace_backed {
            self.with_workspace(|ws| format!("{:?}", ws.route()))
        } else {
            format!(
                "{:?}",
                crate::bridge::shell_route_to_workspace(&self.route)
            )
        }
    }

    /// Inspects the ordered queue without consuming any interaction or fetch.
    pub fn peek_workspace_events(&self) -> Vec<WorkspaceEvent> {
        let mut events = self.pending_workspace_events.clone();
        if let Ok(fetches) = self.pending_fetches.lock() {
            events.extend(fetches.iter().cloned().map(plugin_fetch_event));
        }
        events
    }

    /// Drains pending [`WorkspaceEvent`]s produced by the UI.
    pub fn take_workspace_events(&mut self) -> Vec<WorkspaceEvent> {
        let mut events = std::mem::take(&mut self.pending_workspace_events);
        events.extend(self.legacy_page_events());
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
            self.composer_images.extend(entry.images);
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

    fn keep_composing_on_fork_source(&mut self) {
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
        if self.workspace_backed {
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
            let intent = ForkIntent {
                request: uuid::Uuid::new_v4().to_string(),
                turn,
                prompt,
                model: self.active_model_choice(),
                images: std::mem::take(&mut self.composer_images),
                error: None,
            };
            self.run_alert = None;
            self.send_fork(run, intent);
        } else if !prompt.is_empty() {
            self.composer.clear();
        }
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

    pub(crate) fn retry_fork(&mut self, source: &str) {
        if !self.with_workspace(|ws| {
            matches!(ws.route(), Route::Run(run) if run.0.as_ref() == source)
        }) {
            return;
        }
        if let Some(mut intent) = self.take_failed_fork(source) {
            intent.request = uuid::Uuid::new_v4().to_string();
            intent.error = None;
            self.send_fork(heiko_agent::tool::RunId(source.into()), intent);
            if !self.composer.text.is_empty()
                || !self.composer_images.is_empty()
            {
                self.keep_composing_on_fork_source();
            }
        }
    }

    pub(crate) fn edit_fork(&mut self, source: &str) {
        if !self.with_workspace(|ws| {
            matches!(ws.route(), Route::Run(run) if run.0.as_ref() == source)
        }) {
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
            self.composer_images.extend(intent.images);
        }
    }

    pub(crate) fn dismiss_fork(&mut self, source: &str) {
        self.take_failed_fork(source);
    }

    /// Selects a project in `workspace` when workspace-backed.
    pub fn select_workspace_project(&mut self, id: &ProjectId) {
        if self.workspace_backed {
            self.update_workspace(|ws| {
                let events = ws.select_project(id);
                ((), events)
            });
        } else {
            self.apply(ShellAction::SelectProject(id.0.clone()));
        }
    }

    /// Active project ID for project-scoped surfaces such as Workspace.
    pub fn active_workspace_project_id(&self) -> Option<ProjectId> {
        if self.workspace_backed {
            self.with_workspace(resolve_workspace_project_id)
        } else {
            self.selected_project
                .clone()
                .or_else(|| self.projects.first().map(|p| p.id.clone()))
                .map(ProjectId::from)
        }
    }

    /// Motivated sidebar indicator for the active project's Workspace entry
    /// (`Conflict` > `Dirty` > `None`, ADR 0078 §6).
    pub fn active_workspace_sidebar_indicator(
        &self,
    ) -> Option<WorkspaceSidebarIndicator> {
        if !self.workspace_backed {
            return None;
        }
        self.with_workspace(|ws| {
            let proj_id = resolve_workspace_project_id(ws)?;
            ws.project_workspace(&proj_id)
                .and_then(|snap| snap.sidebar_indicator())
        })
    }

    /// Speeds for the composer's model, in picker order.
    pub fn composer_speeds(&self) -> impl Iterator<Item = Speed> + '_ {
        let active = self.models.iter().find(|model| model.active);
        Speed::ALL.into_iter().filter(move |speed| {
            speed.is_standard()
                || active.is_some_and(|model| model.speeds.contains(speed))
        })
    }

    /// Active model, reasoning effort, and generation speed for a turn.
    pub fn active_model_choice(&self) -> ModelChoice {
        if self.workspace_backed {
            let mut choice = self.with_workspace(|ws| {
                let agent = if ws.synced.catalog.agent.is_empty() {
                    "coder"
                } else {
                    ws.synced.catalog.agent.as_str()
                };
                ws.synced.catalog.models.default_for(agent)
            });
            choice.effort = self.selected_effort;
            choice.speed = self.selected_speed;
            choice
        } else {
            let model = self
                .models
                .iter()
                .find(|m| m.active)
                .or_else(|| self.models.first())
                .map(|m| m.id.clone())
                .unwrap_or_else(|| "gpt-6.2-sol".to_owned());
            ModelChoice::new(model, self.selected_effort)
                .with_speed(self.selected_speed)
        }
    }

    /// Dispatches one [`ProjectWorkspaceIntent`] to the active project's
    /// Workspace reducer and queues any resulting [`WorkspaceEvent`]s.
    pub fn dispatch_project_workspace(
        &mut self,
        intent: ProjectWorkspaceIntent,
    ) {
        if self.workspace_backed {
            let start = self.pending_workspace_events.len();
            self.update_workspace(|ws| {
                let Some(proj_id) = resolve_workspace_project_id(ws) else {
                    return ((), Vec::new());
                };
                let events = ws.project_workspace_intent(proj_id, intent);
                ((), events)
            });
            for event in &mut self.pending_workspace_events[start..] {
                if let WorkspaceEvent::ForkRunFromWorkspaceDependency {
                    project,
                    request,
                    ..
                } = event
                {
                    let id = uuid::Uuid::new_v4().to_string();
                    *request = Some(id.clone());
                    self.pending_open_fork =
                        Some((Route::Workspace, Some(project.clone()), id));
                } else if let WorkspaceEvent::StartRunFromWorkspace {
                    project,
                    request,
                    ..
                } = event
                {
                    if let Some(id) = request {
                        self.pending_open_fork = Some((
                            Route::Workspace,
                            Some(project.clone()),
                            id.clone(),
                        ));
                    }
                }
            }
        }
    }

    /// Creates a realistic sample workspace for previews, `--snap`, and headless tests.
    pub fn sample() -> Self {
        let mut state = Self::new(1440.0);
        state.selected_project = Some("heiko".to_owned());
        state.projects = vec![
            ProjectSummary {
                id: "heiko".to_owned(),
                name: "heiko".to_owned(),
                repo_count: 2,
                active_runs: 2,
            },
            ProjectSummary {
                id: "docs".to_owned(),
                name: "docs".to_owned(),
                repo_count: 1,
                active_runs: 0,
            },
        ];
        state.runs = vec![
            RunSummary {
                id: "run-1".to_owned(),
                parent_id: None,
                project_id: "heiko".to_owned(),
                title: "Responsive Rune shell layout".to_owned(),
                status: RunStatus::Running,
                needs_attention: true,
                model: "claude-sonnet-4".to_owned(),
                repository: "heiko".to_owned(),
                branch: "rune-shell".to_owned(),
                tokens_used: 184_200,
                token_budget: 1_000_000,
                transcript: vec![
                    TranscriptItem::User {
                        id: "m-1".to_owned(),
                        author: "you".to_owned(),
                        body: "Build the responsive shell across desktop, narrow, and phone sizes.".to_owned(),
                    },
                    TranscriptItem::Step {
                        id: "s-1".to_owned(),
                        step: SpineStep {
                            index: 1,
                            kind: ToolKind::Look,
                            verb: "read".to_owned(),
                            subject: "crates/heiko-ui-data/src/theme.rs".to_owned(),
                            receipt: "1,343 lines".to_owned(),
                            state: SpineStepState::Done,
                        },
                    },
                    TranscriptItem::Step {
                        id: "s-2".to_owned(),
                        step: SpineStep {
                            index: 2,
                            kind: ToolKind::Change,
                            verb: "write".to_owned(),
                            subject: "crates/heiko-ui-rune/src/shell.rs".to_owned(),
                            receipt: "+240 -0".to_owned(),
                            state: SpineStepState::Done,
                        },
                    },
                    TranscriptItem::Step {
                        id: "s-3".to_owned(),
                        step: SpineStep {
                            index: 3,
                            kind: ToolKind::Run,
                            verb: "exec".to_owned(),
                            subject: "cargo nextest run --release -p heiko-ui-rune".to_owned(),
                            receipt: String::new(),
                            state: SpineStepState::Running,
                        },
                    },
                    TranscriptItem::Assistant {
                        id: "m-2".to_owned(),
                        agent: "heiko".to_owned(),
                        body: "Desktop, narrow, and phone layouts now share one state reducer and zero-overflow layout rules.".to_owned(),
                    },
                ],
            },
            RunSummary {
                id: "run-2".to_owned(),
                parent_id: None,
                project_id: "heiko".to_owned(),
                title: "Audit token budget counters".to_owned(),
                status: RunStatus::Waiting,
                needs_attention: true,
                model: "gpt-5.4".to_owned(),
                repository: "heiko".to_owned(),
                branch: "token-audit".to_owned(),
                tokens_used: 62_400,
                token_budget: 1_000_000,
                transcript: vec![
                    TranscriptItem::User {
                        id: "m-3".to_owned(),
                        author: "you".to_owned(),
                        body: "Verify daily token caps reset at midnight UTC.".to_owned(),
                    },
                    TranscriptItem::Step {
                        id: "s-4".to_owned(),
                        step: SpineStep {
                            index: 1,
                            kind: ToolKind::People,
                            verb: "ask".to_owned(),
                            subject: "Confirm reset timezone policy".to_owned(),
                            receipt: String::new(),
                            state: SpineStepState::WaitsOnYou,
                        },
                    },
                ],
            },
            RunSummary {
                id: "run-3".to_owned(),
                parent_id: None,
                project_id: "docs".to_owned(),
                title: "Refresh keyboard shortcut guide".to_owned(),
                status: RunStatus::Done,
                needs_attention: false,
                model: "claude-sonnet-4".to_owned(),
                repository: "docs".to_owned(),
                branch: "main".to_owned(),
                tokens_used: 29_100,
                token_budget: 500_000,
                transcript: vec![TranscriptItem::Assistant {
                    id: "m-4".to_owned(),
                    agent: "heiko".to_owned(),
                    body: "Updated Ctrl+K search and navigation shortcuts.".to_owned(),
                }],
            },
        ];
        state.inbox = vec![
            InboxItem {
                id: "in-1".to_owned(),
                run_id: "run-2".to_owned(),
                project_id: "heiko".to_owned(),
                title: "Confirm reset timezone policy".to_owned(),
                summary:
                    "Audit token budget counters is waiting on your answer."
                        .to_owned(),
                status: RunStatus::Waiting,
            },
            InboxItem {
                id: "in-2".to_owned(),
                run_id: "run-1".to_owned(),
                project_id: "heiko".to_owned(),
                title: "Responsive Rune shell layout".to_owned(),
                summary: "Verification suite is running on branch rune-shell."
                    .to_owned(),
                status: RunStatus::Running,
            },
        ];
        state.models = vec![
            ModelEntry {
                id: "claude-sonnet-4".to_owned(),
                name: "Claude Sonnet 4".to_owned(),
                provider: "Anthropic".to_owned(),
                context_tokens: 200_000,
                active: true,
                speeds: Vec::new(),
            },
            ModelEntry {
                id: "gpt-5.4".to_owned(),
                name: "GPT-5.4".to_owned(),
                provider: "OpenAI".to_owned(),
                context_tokens: 256_000,
                active: false,
                speeds: Vec::new(),
            },
            ModelEntry {
                id: "gemini-2.5-pro".to_owned(),
                name: "Gemini 2.5 Pro".to_owned(),
                provider: "Google".to_owned(),
                context_tokens: 1_000_000,
                active: false,
                speeds: Vec::new(),
            },
        ];
        state.plugins = vec![
            PluginEntry {
                name: "checks".to_owned(),
                summary: "Runs repository test and lint checks after edits"
                    .to_owned(),
                enabled: true,
                accent: Some(Accent::Teal),
                is_luau: false,
                status_note: None,
            },
            PluginEntry {
                name: "memory".to_owned(),
                summary: "Recalls project notes across runs".to_owned(),
                enabled: true,
                accent: Some(Accent::Purple),
                is_luau: false,
                status_note: None,
            },
            PluginEntry {
                name: "search".to_owned(),
                summary: "Indexes repository symbols and files".to_owned(),
                enabled: false,
                accent: Some(Accent::Cyan),
                is_luau: false,
                status_note: None,
            },
        ];
        state.repositories = vec![
            RepoEntry {
                id: RepoId("heiko".to_owned()),
                name: "heiko".to_owned(),
                branch: "rune-shell".to_owned(),
                changed_files: 4,
            },
            RepoEntry {
                id: RepoId("docs".to_owned()),
                name: "docs".to_owned(),
                branch: "main".to_owned(),
                changed_files: 0,
            },
        ];
        state
    }

    /// Applies one [`ShellAction`] through the shell's deterministic reducer.
    pub fn apply(&mut self, action: ShellAction) {
        match action {
            ShellAction::Navigate(target) => {
                self.composer_popover.close();
                if self.workspace_backed {
                    let prev = self.route.clone();
                    let ws_target =
                        crate::bridge::shell_route_to_workspace(&target);
                    self.navigate_workspace(ws_target);
                    if prev != target {
                        self.observation.record(|| ShellEvent::Navigated {
                            from: prev,
                            to: target,
                        });
                    }
                    return;
                }
                if self.route != target {
                    let prev =
                        std::mem::replace(&mut self.route, target.clone());
                    self.back_stack.push(prev.clone());
                    if self.back_stack.len() > MAX_BACK_STACK {
                        let excess = self.back_stack.len() - MAX_BACK_STACK;
                        self.back_stack.drain(0..excess);
                    }
                    self.commands.push(ShellCommand::OpenRoute {
                        route: target.clone(),
                    });
                    self.observation.record(|| ShellEvent::Navigated {
                        from: prev,
                        to: target,
                    });
                }
                match self.overlay.dismiss() {
                    Some(ShellOverlay::PhoneDrawer) => {
                        self.observation.record(|| {
                            ShellEvent::PhoneDrawerChanged { open: false }
                        });
                    }
                    Some(ShellOverlay::Search) => {
                        self.observation.record(|| ShellEvent::SearchChanged {
                            open: false,
                        });
                    }
                    Some(ShellOverlay::Inspector) => {
                        self.observation.record(|| {
                            ShellEvent::InspectorChanged { open: false }
                        });
                    }
                    None | Some(ShellOverlay::None) => {}
                }
            }
            ShellAction::GoBack => {
                self.composer_popover.close();
                if self.workspace_backed {
                    let from = self.route.clone();
                    self.update_workspace(|ws| {
                        let events = ws.go_back();
                        ((), events)
                    });
                    let to = self.route.clone();
                    if from != to {
                        self.observation
                            .record(|| ShellEvent::Navigated { from, to });
                    }
                    return;
                }
                if let Some(prev) = self.back_stack.pop() {
                    let from = std::mem::replace(&mut self.route, prev.clone());
                    self.commands.push(ShellCommand::OpenRoute {
                        route: prev.clone(),
                    });
                    self.observation
                        .record(|| ShellEvent::Navigated { from, to: prev });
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
            ShellAction::ClosePhoneDrawer => {
                if self.overlay.close_phone_drawer() {
                    self.observation.record(|| {
                        ShellEvent::PhoneDrawerChanged { open: false }
                    });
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
            ShellAction::CloseInspectorDrawer => {
                if self.overlay.close_inspector() {
                    self.observation.record(|| ShellEvent::InspectorChanged {
                        open: false,
                    });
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
                    self.search_cursor.reset();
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
                if self.workspace_backed {
                    self.update_workspace(|ws| {
                        let events = ws.select_project(&ProjectId::from(
                            project_id.clone(),
                        ));
                        ((), events)
                    });
                    self.observation
                        .record(|| ShellEvent::ProjectSelected { project_id });
                    return;
                }
                self.selected_project = Some(project_id.clone());
                self.selected_inbox_item = None;
                self.commands.push(ShellCommand::SelectProject {
                    project_id: project_id.clone(),
                });
                self.observation
                    .record(|| ShellEvent::ProjectSelected { project_id });
            }
            ShellAction::SubmitPrompt => {
                let prompt = self.composer.text.trim().to_owned();
                if prompt.is_empty() && self.composer_images.is_empty() {
                    return;
                }
                self.keep_composing_on_fork_source();
                let is_slash = prompt.starts_with('/');
                if let Some(rest) = prompt.strip_prefix('/') {
                    let mut parts = rest.splitn(2, char::is_whitespace);
                    let name = format!("/{}", parts.next().unwrap_or_default());
                    if self.consume_builtin_slash_command(&name) {
                        return;
                    }
                    if !self.workspace_backed {
                        let args =
                            parts.next().unwrap_or_default().trim().to_owned();
                        self.clear_composer_draft_in_workspace();
                        self.commands
                            .push(ShellCommand::RunSlashCommand { name, args });
                        self.observation.record(|| {
                            ShellEvent::PromptSubmitted {
                                route: self.route.clone(),
                                prompt,
                            }
                        });
                        return;
                    }
                }
                if self.workspace_backed {
                    let (ws_route, target_run, target_unavailable) = self
                        .with_workspace(|ws| {
                            let target = ws.composer_target_run();
                            let unavailable =
                                target.as_ref().is_some_and(|id| {
                                    ws.synced
                                        .runs
                                        .iter()
                                        .find(|r| &r.id == id)
                                        .map_or(is_slash, |r| {
                                            r.ending.is_some()
                                        })
                                });
                            (ws.route().clone(), target, unavailable)
                        });
                    if target_unavailable {
                        return;
                    }
                    if matches!(ws_route, Route::Inbox { .. })
                        && target_run.is_none()
                    {
                        return;
                    }
                    self.clear_composer_draft_in_workspace();
                    let attached_images =
                        std::mem::take(&mut self.composer_images);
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
                                let at = heiko_ui_plugin::points::AtRun {
                                    run: info,
                                };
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
                    return;
                }
                let target_run_id = match &self.route {
                    ShellRoute::Run(run_id) => Some(run_id.clone()),
                    ShellRoute::Inbox => match self.inbox_preview_item() {
                        Some(item) => Some(item.run_id.clone()),
                        None => return,
                    },
                    _ => None,
                };
                self.composer.clear();
                let attached_images = std::mem::take(&mut self.composer_images);
                if let Some(run_id) = target_run_id {
                    if let Some(run) =
                        self.runs.iter_mut().find(|r| r.id == run_id)
                    {
                        let msg_id =
                            format!("m-user-{}", run.transcript.len() + 1);
                        let body = if prompt.is_empty() {
                            format!(
                                "[{} image{}]",
                                attached_images.len(),
                                if attached_images.len() == 1 {
                                    ""
                                } else {
                                    "s"
                                }
                            )
                        } else {
                            prompt.clone()
                        };
                        run.transcript.push(TranscriptItem::User {
                            id: msg_id,
                            author: "you".to_owned(),
                            body,
                        });
                        run.status = RunStatus::Running;
                    }
                    self.commands.push(ShellCommand::SendMessage {
                        run_id,
                        prompt: prompt.clone(),
                        images: attached_images,
                    });
                    self.observation.record(|| ShellEvent::PromptSubmitted {
                        route: self.route.clone(),
                        prompt,
                    });
                } else {
                    let new_id = format!("run-{}", self.runs.len() + 1);
                    let project_id = self
                        .selected_project
                        .clone()
                        .unwrap_or_else(|| "heiko".to_owned());
                    let title = prompt
                        .lines()
                        .next()
                        .filter(|line| !line.is_empty())
                        .unwrap_or("New run")
                        .chars()
                        .take(48)
                        .collect::<String>();
                    let model = self
                        .models
                        .iter()
                        .find(|m| m.active)
                        .map(|m| m.id.clone())
                        .unwrap_or_else(|| "claude-sonnet-4".to_owned());
                    let body = if prompt.is_empty() {
                        format!(
                            "[{} image{}]",
                            attached_images.len(),
                            if attached_images.len() == 1 { "" } else { "s" }
                        )
                    } else {
                        prompt.clone()
                    };
                    self.runs.insert(
                        0,
                        RunSummary {
                            id: new_id.clone(),
                            parent_id: None,
                            project_id: project_id.clone(),
                            title,
                            status: RunStatus::Running,
                            needs_attention: false,
                            model,
                            repository: project_id,
                            branch: "main".to_owned(),
                            tokens_used: 0,
                            token_budget: 1_000_000,
                            transcript: vec![TranscriptItem::User {
                                id: "m-1".to_owned(),
                                author: "you".to_owned(),
                                body,
                            }],
                        },
                    );
                    self.commands.push(ShellCommand::NewRun {
                        project_id: self.selected_project.clone(),
                        prompt: prompt.clone(),
                        images: attached_images,
                    });
                    self.observation.record(|| ShellEvent::PromptSubmitted {
                        route: self.route.clone(),
                        prompt,
                    });
                    self.apply(ShellAction::Navigate(ShellRoute::Run(new_id)));
                }
            }
            ShellAction::SaveForLater => self.save_composer_for_later(),
            ShellAction::AttachComposerImage(image) => {
                self.keep_composing_on_fork_source();
                self.composer_images.push(image);
            }
            ShellAction::RemoveComposerImage(idx) => {
                if idx < self.composer_images.len() {
                    self.keep_composing_on_fork_source();
                    self.composer_images.remove(idx);
                }
            }
            ShellAction::ClearComposerImages => {
                if !self.composer_images.is_empty() {
                    self.keep_composing_on_fork_source();
                }
                self.composer_images.clear();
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
                if self.workspace_backed {
                    if let Route::Run(run) =
                        self.with_workspace(|ws| ws.route().clone())
                    {
                        self.stop_run(&run);
                    }
                    return;
                }
                if let ShellRoute::Run(run_id) = &self.route {
                    self.cancelling_runs.insert(run_id.clone());
                    self.commands.push(ShellCommand::StopRun {
                        run_id: run_id.clone(),
                    });
                }
            }
            ShellAction::ForkActiveRun => {
                self.fork_active_run(None);
            }
            ShellAction::ForkActiveRunAt(turn) => {
                self.fork_active_run(Some(turn));
            }
            ShellAction::ActivateModel(model_id) => {
                self.composer_popover.close();
                if self.workspace_backed {
                    let effort = self.selected_effort;
                    let speed = self.selected_speed;
                    self.update_workspace(|ws| {
                        let agent = if ws.synced.catalog.agent.is_empty() {
                            "coder".to_owned()
                        } else {
                            ws.synced.catalog.agent.clone()
                        };
                        let choice = ws.synced.catalog.models.fit(
                            heiko_ui_state::models::ModelChoice::new(
                                model_id.clone(),
                                effort,
                            )
                            .with_speed(speed),
                        );
                        ws.synced
                            .catalog
                            .models
                            .settings
                            .set_default(&agent, choice.clone());
                        (
                            (),
                            vec![WorkspaceEvent::SetDefaultModel {
                                agent,
                                choice,
                                class_a: None,
                            }],
                        )
                    });
                    return;
                }
                for model in &mut self.models {
                    model.active = model.id == model_id;
                }
                if !self
                    .composer_speeds()
                    .any(|speed| speed == self.selected_speed)
                {
                    self.selected_speed = Speed::Standard;
                }
            }
            ShellAction::SetEffort(effort) => {
                self.selected_effort = effort;
                self.composer_popover.close();
                if self.workspace_backed {
                    self.update_workspace(|ws| {
                        let agent = if ws.synced.catalog.agent.is_empty() {
                            "coder".to_owned()
                        } else {
                            ws.synced.catalog.agent.clone()
                        };
                        let mut choice =
                            ws.synced.catalog.models.default_for(&agent);
                        choice.effort = effort;
                        ws.synced
                            .catalog
                            .models
                            .settings
                            .set_default(&agent, choice.clone());
                        (
                            (),
                            vec![WorkspaceEvent::SetDefaultModel {
                                agent,
                                choice,
                                class_a: None,
                            }],
                        )
                    });
                }
            }
            ShellAction::SetSpeed(speed) => {
                self.composer_popover.close();
                if !self.composer_speeds().any(|offered| offered == speed) {
                    return;
                }
                self.selected_speed = speed;
                if self.workspace_backed {
                    self.update_workspace(|ws| {
                        let agent = if ws.synced.catalog.agent.is_empty() {
                            "coder".to_owned()
                        } else {
                            ws.synced.catalog.agent.clone()
                        };
                        let choice = ws
                            .synced
                            .catalog
                            .models
                            .default_for(&agent)
                            .with_speed(speed);
                        ws.synced
                            .catalog
                            .models
                            .settings
                            .set_default(&agent, choice.clone());
                        (
                            (),
                            vec![WorkspaceEvent::SetDefaultModel {
                                agent,
                                choice,
                                class_a: None,
                            }],
                        )
                    });
                }
            }
            ShellAction::SelectIssue(issue) => {
                self.update_workspace(|ws| {
                    ws.select_new_run_issue(issue);
                    ((), Vec::new())
                });
                self.composer_popover.close();
            }
            ShellAction::TogglePlugin(plugin_name) => {
                let Some(plugin) = self
                    .plugins
                    .iter_mut()
                    .find(|p| p.name == plugin_name && p.is_luau)
                else {
                    return;
                };
                plugin.enabled = !plugin.enabled;
                let enabled = plugin.enabled;
                if self.workspace_backed {
                    let name = plugin_name;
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
                                request: None,
                            },
                        );
                    }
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
                if self.workspace_backed {
                    self.navigate_workspace(Route::Inbox {
                        done,
                        item: Some(item_id),
                    });
                } else {
                    self.selected_inbox_item = Some(item_id);
                }
            }
            ShellAction::SetInboxDone(done) => {
                if self.workspace_backed {
                    self.navigate_workspace(Route::Inbox { done, item: None });
                } else {
                    self.inbox_done = done;
                    self.selected_inbox_item = None;
                }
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

    /// The run id when the active route is a `Run` screen.
    pub fn active_run_id(&self) -> Option<RunId> {
        if self.workspace_backed {
            self.with_workspace(|ws| match ws.route() {
                Route::Run(id) => Some(id.0.to_string()),
                _ => None,
            })
        } else {
            match &self.route {
                ShellRoute::Run(id) => Some(id.clone()),
                _ => None,
            }
        }
    }

    /// Whether the active run can currently be cancelled.
    pub fn can_cancel_active_run(&self) -> bool {
        if self.workspace_backed {
            return self.with_workspace(|ws| {
                let Route::Run(id) = ws.route() else {
                    return false;
                };
                ws.synced
                    .runs
                    .iter()
                    .find(|r| &r.id == id)
                    .is_some_and(|r| r.status.is_live())
            });
        }
        let ShellRoute::Run(id) = &self.route else {
            return false;
        };
        self.runs.iter().find(|r| &r.id == id).is_some_and(|r| {
            matches!(r.status, RunStatus::Running | RunStatus::Waiting)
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
        if self.workspace_backed {
            self.with_workspace(|ws| {
                matches!(ws.route(), Route::Inbox { done: true, .. })
            })
        } else {
            self.inbox_done
        }
    }

    /// Waiting run items in the Inbox scoped to the active project.
    pub fn waiting_inbox_items(&self) -> Vec<&InboxItem> {
        if self.workspace_backed {
            return self.inbox.iter().collect();
        }
        let active = self.selected_project.as_deref();
        self.inbox
            .iter()
            .filter(|item| {
                active.is_none_or(|proj| {
                    item.project_id.is_empty() || item.project_id == proj
                })
            })
            .collect()
    }

    /// Project-scoped plugin items waiting in `points::INBOX`.
    pub fn plugin_inbox_items(
        &self,
    ) -> Vec<(&'static str, heiko_ui_plugin::points::InboxItem)> {
        if !self.workspace_backed {
            return Vec::new();
        }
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
        let active_proj = self
            .active_workspace_project_id()
            .map(|p| p.0)
            .or_else(|| self.selected_project.clone());
        let active_plugin_ids: HashSet<String> = self
            .plugin_inbox_items()
            .into_iter()
            .map(|(_, item)| item.id)
            .collect();
        let active_waiting_runs: HashSet<&str> = self
            .waiting_inbox_items()
            .into_iter()
            .map(|item| item.run_id.as_str())
            .collect();

        let mut entries = Vec::new();
        let mut seen_ids = HashSet::new();

        for item in &self.resolved_inbox {
            if active_plugin_ids.contains(&item.id) {
                continue;
            }
            if let Some(proj) = active_proj.as_deref()
                && !item.project_id.is_empty()
                && item.project_id != proj
            {
                continue;
            }
            if seen_ids.insert(item.id.clone()) {
                entries.push(item.clone());
            }
        }

        for item in &self.inbox_done_items {
            if active_waiting_runs.contains(item.run_id.as_str()) {
                continue;
            }
            if let Some(proj) = active_proj.as_deref()
                && !item.project_id.is_empty()
                && item.project_id != proj
            {
                continue;
            }
            if seen_ids.insert(item.id.clone()) {
                entries.push(ResolvedInboxItem {
                    id: item.id.clone(),
                    project_id: item.project_id.clone(),
                    run_id: Some(item.run_id.clone()),
                    title: item.title.clone(),
                    summary: item.summary.clone(),
                    resolution: item.status.label().to_owned(),
                });
            }
        }

        entries
    }

    /// Number of items currently requiring attention in the active project's
    /// Inbox (waiting runs plus project-scoped plugin inbox items).
    pub fn attention_count(&self) -> usize {
        self.waiting_inbox_items().len() + self.plugin_inbox_items().len()
    }

    /// Number of resolved items currently shown on the active project's Done tab.
    pub fn done_inbox_count(&self) -> usize {
        self.done_inbox_entries().len()
    }

    /// Active run when the route targets a specific run, or the first run as fallback for inspector previews.
    pub fn active_run(&self) -> Option<&RunSummary> {
        match &self.route {
            ShellRoute::Run(id)
            | ShellRoute::Plan(id)
            | ShellRoute::PullRequest(id)
            | ShellRoute::Compare { main: id, .. } => {
                self.runs.iter().find(|r| &r.id == id)
            }
            _ => self.runs.first(),
        }
    }

    /// The inbox item currently shown in the desktop preview pane, resolved
    /// from [`HeadlessWorkspace::inbox_preview_run`] when workspace-backed.
    pub fn inbox_preview_item(&self) -> Option<&InboxItem> {
        if self.is_inbox_done_tab() {
            return None;
        }
        if self.workspace_backed {
            let run_id = self.with_workspace(|ws| ws.inbox_preview_run())?;
            return self
                .inbox
                .iter()
                .find(|item| item.run_id == run_id.0.as_ref());
        }
        let visible = self.waiting_inbox_items();
        if let Some(selected) = self.selected_inbox_item.as_deref()
            && let Some(found) = visible
                .iter()
                .copied()
                .find(|item| item.id == selected || item.run_id == selected)
        {
            return Some(found);
        }
        visible.into_iter().next()
    }

    /// The resolved Done item currently shown in the desktop Done preview pane.
    pub fn done_preview_item(&self) -> Option<ResolvedInboxItem> {
        if !self.is_inbox_done_tab() {
            return None;
        }
        let entries = self.done_inbox_entries();
        let selected_id = if self.workspace_backed {
            self.with_workspace(|ws| match ws.route() {
                Route::Inbox {
                    done: true,
                    item: Some(id),
                } => Some(id.clone()),
                _ => None,
            })
        } else {
            self.selected_inbox_item.clone()
        };
        if let Some(selected) = selected_id.as_deref()
            && let Some(found) =
                entries.iter().find(|entry| entry.id == selected).cloned()
        {
            return Some(found);
        }
        entries.into_iter().next()
    }

    /// Sets the composer text directly (used by slash commands, plugin actions,
    /// and headless tests) and records the edit in the shared draft CRDT when
    /// workspace-backed.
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
        if !self.workspace_backed {
            return;
        }
        let text = self.composer.text.clone();
        let event = {
            let mut ws = self
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            ws.fields.composer.set_text(text);
            ws.composer_changed(now_nanos)
        };
        if let Some(ev) = event {
            self.pending_workspace_events.push(ev);
        }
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
                self.composer_images.clear();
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
    /// active draft key when workspace-backed.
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
        if !self.workspace_backed {
            return;
        }
        let event = {
            let mut ws = self
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            ws.clear_composer_draft(now_nanos)
        };
        if let Some(ev) = event {
            self.pending_workspace_events.push(ev);
        }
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
            let (title, body) = self
                .with_workspace(|ws| ws.pull_request_text(run, repo))
                .unwrap_or_default();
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

    /// Writes `repo`'s pull request fields in `run` into the workspace,
    /// which is what opening sends (issue #104).
    pub(crate) fn sync_pr_input(
        &mut self,
        run: &heiko_agent::tool::RunId,
        repo: &str,
    ) {
        let input = self.pr_input(run, repo);
        let (title, body) = (input.title.text.clone(), input.body.text.clone());
        self.update_workspace(|ws| {
            ws.edit_pull_request(run, repo, title, body);
            ((), Vec::new())
        });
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
        if !self.workspace_backed {
            return;
        }
        let field_key = crate::plugins::plugin_input_key(plugin, key, false);
        self.synced_plugin_inputs
            .entry(field_key.clone())
            .or_insert_with(|| (plugin.to_owned(), key.to_owned()));
        let Some(text) =
            self.plugin_inputs.get(&field_key).map(|e| e.text.clone())
        else {
            return;
        };
        let event = {
            let mut ws = self
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            ws.set_plugin_draft(plugin, key, text, now_nanos)
        };
        if let Some(ev) = event {
            self.pending_workspace_events.push(ev);
        }
    }

    /// Clears a non-secret plugin input's collaborative draft in
    /// `HeadlessWorkspace` (e.g. on submit when `keep == false`).
    pub fn clear_plugin_input_draft_in_workspace(
        &mut self,
        plugin: &str,
        key: &str,
    ) {
        if !self.workspace_backed {
            return;
        }
        let now_nanos = heiko_ui_state::class_a::now_nanos();
        let event = {
            let mut ws = self
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            ws.set_plugin_draft(plugin, key, String::new(), now_nanos)
        };
        if let Some(ev) = event {
            self.pending_workspace_events.push(ev);
        }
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
        if self.composer.text != workspace_text {
            if key_changed {
                self.composer.replace_text(workspace_text.to_owned());
            } else {
                merge_remote_text(
                    &mut self.composer,
                    workspace_text.to_owned(),
                );
            }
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
        let has_composer = if self.workspace_backed {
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
        } else {
            self.has_active_composer()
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
        if self.workspace_backed {
            self.with_workspace(|ws| ws.composer_draft_key().is_some())
        } else {
            matches!(
                self.route,
                ShellRoute::NewRun | ShellRoute::Run(_) | ShellRoute::Inbox
            )
        }
    }

    /// Attaches any image(s) carried by `content` (image files or raw PNG
    /// bitmap) to the composer draft. Returns `true` when at least one image
    /// was attached so a text-input paste hook can consume the paste.
    pub fn attach_clipboard_content(
        &mut self,
        content: &rune::ClipboardContent,
    ) -> bool {
        let mut attached = 0usize;
        for path in content.files() {
            let Some(mime) = image_mime_for_path(path) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            if bytes.is_empty()
                || bytes.len() > rune::clipboard::MAX_IMAGE_BYTES
            {
                continue;
            }
            let dimensions = if mime == "image/png" {
                rune::clipboard::ClipboardImage::from_png(bytes.as_slice())
                    .map(|img| img.size())
            } else {
                None
            };
            let label = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!("Image {}", self.composer_images.len() + 1)
                });
            self.composer_images.push(ComposerImage::from_bytes(
                label, mime, &bytes, dimensions,
            ));
            attached += 1;
        }
        if attached == 0
            && let Some(img) = content.image()
        {
            let label = format!("Image {}", self.composer_images.len() + 1);
            self.composer_images.push(ComposerImage::from_bytes(
                label,
                "image/png",
                img.png(),
                Some(img.size()),
            ));
            attached += 1;
        }
        if attached > 0 {
            self.keep_composing_on_fork_source();
        }
        attached > 0
    }

    /// Matches typed command prefixes and lets the toolbar browse all commands.
    pub fn slash_suggestions(&self) -> Vec<&'static SlashCommand> {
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

    /// Drains all queued outgoing [`ShellCommand`]s.
    pub fn drain_commands(&mut self) -> Vec<ShellCommand> {
        std::mem::take(&mut self.commands)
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

    /// Serializable snapshot of the shell state.
    pub fn snapshot(&self) -> ShellStateSnapshot {
        ShellStateSnapshot {
            route: self.route.clone(),
            layout: self.layout,
            viewport_width: self.viewport_width.round() as u32,
            back_stack: self.back_stack.clone(),
            phone_drawer_open: self.overlay.is_phone_drawer(),
            inspector_open: self.inspector_open,
            inspector_visible: self.inspector_visible(),
            search_open: self.overlay.is_search(),
            search_query: self.search_input.text.clone(),
            composer_text: self.composer.text.clone(),
            selected_project: self.selected_project.clone(),
            pending_commands: self.commands.len(),
        }
    }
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
    fn selected_effort_defaults_to_medium() {
        let state = RuneShellState::default();
        assert_eq!(
            state.selected_effort,
            heiko_ui_state::models::Effort::Medium
        );
    }

    #[test]
    fn shell_route_slug_and_json_roundtrip_every_variant() {
        let routes = [
            ShellRoute::Inbox,
            ShellRoute::Issues,
            ShellRoute::Issue("is-3f2a".into()),
            ShellRoute::Runs,
            ShellRoute::More,
            ShellRoute::NewRun,
            ShellRoute::Run("run-1".into()),
            ShellRoute::Plan("run-1".into()),
            ShellRoute::PullRequest("run-1".into()),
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
        for route in routes {
            let slug = route.slug();
            assert_eq!(ShellRoute::parse(&slug), Some(route.clone()), "{slug}");
            let json = serde_json::to_string(&route).expect("serialize route");
            let decoded: ShellRoute =
                serde_json::from_str(&json).expect("deserialize route");
            assert_eq!(decoded, route, "{json}");
        }
    }

    #[test]
    fn desktop_action_queues_drains_and_roundtrips_json() {
        let actions = vec![
            DesktopAction::OpenUrl("https://github.com/cfcosta/heiko".into()),
            DesktopAction::RevealPath(PathBuf::from("/tmp/ws/repo/src/lib.rs")),
            DesktopAction::OpenPath(PathBuf::from("/tmp/ws/repo")),
            DesktopAction::OpenInEditor {
                dir: PathBuf::from("/tmp/ws/repo"),
                file: Some(PathBuf::from("/tmp/ws/repo/src/main.rs")),
            },
            DesktopAction::OpenTerminal {
                dir: PathBuf::from("/tmp/ws/repo"),
            },
        ];
        let mut state = RuneShellState::default();
        for act in &actions {
            let encoded =
                serde_json::to_string(act).expect("serialize DesktopAction");
            let decoded: DesktopAction = serde_json::from_str(&encoded)
                .expect("deserialize DesktopAction");
            assert_eq!(&decoded, act);
            state.push_desktop_action(decoded);
        }
        assert_eq!(state.take_desktop_actions(), actions);
        assert!(state.take_desktop_actions().is_empty());
    }
}
