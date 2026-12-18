//! Toolkit-agnostic shell value types shared between `heiko-ui-shell` and UI
//! renderers (e.g. `heiko-ui-rune`).

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_ui_data::theme::{NARROW_MAX_PX, PHONE_MAX_PX};
use heiko_ui_state::{
    catalog::Catalog,
    models::{ModelChoice, Speed},
    route::Route,
    run_display::RunDisplay,
};
use serde::{Deserialize, Serialize};

use crate::{
    machines::ComposerPopover,
    text_buffer::{EditBuffer, TextBuffer},
};

/// Returns the active default agent name from the catalog, falling back to `"coder"`.
pub fn default_agent(catalog: &Catalog) -> &str {
    if catalog.agent.is_empty() {
        "coder"
    } else {
        catalog.agent.as_str()
    }
}

/// Stable identifier for a run.
pub type RunId = String;

/// Which surface hosts the composer field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerMode {
    NewRun,
    Run,
    Preview,
}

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

/// Host-local desktop action requested by the shell or a plugin.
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

/// On-demand view of a waiting run in the Inbox, computed from `HeadlessWorkspace`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingInboxRun {
    pub id: String,
    pub run_id: RunId,
    pub title: String,
    pub summary: String,
    pub display: RunDisplay,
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

pub fn inbox_plugin_resolution_id(plugin: &str, item: &str) -> String {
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

/// Discrete event recorded by the shell reducer for inspection in tests and screen runners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    Navigated { from: Route, to: Route },
    Resized { width: u32, layout: ShellLayout },
    PhoneDrawerChanged { open: bool },
    InspectorChanged { open: bool },
    SearchChanged { open: bool },
    ProjectSelected { project_id: String },
    WorkspaceRepositoryFiltered { repository: Option<String> },
    PromptSubmitted { route: Route, prompt: String },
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
pub struct ForkIntent {
    pub request: String,
    pub turn: Option<u32>,
    pub prompt: String,
    pub model: ModelChoice,
    pub images: Vec<ComposerImage>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct ComposerSave {
    pub plugin: &'static str,
    pub request: Option<String>,
    pub draft: heiko_crdt::egwalker::DraftSlot,
    pub error: Option<String>,
}

impl ComposerSave {
    pub fn pending(&self) -> bool {
        self.request.is_some()
    }

    pub fn submitted_text(&self) -> &str {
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

/// Actions applied to shell state by UI handlers, keyboard shortcuts, or tests.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellAction {
    Navigate(Route),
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
pub enum ShipPending {
    Writing,
    Opening,
    Merging,
}

/// Minimal per-run client-side shipping state: in-flight request, last error,
/// and unsent draft title/body edits before opening.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShipRequest {
    pub pending: Option<ShipPending>,
    pub error: Option<String>,
    pub edits: Vec<heiko_ui_state::pull_request::PrDraftEdit>,
}

/// One pull request's title and description fields (issue #104).
#[derive(Debug, Clone, Default)]
pub struct PrInput<E: EditBuffer = TextBuffer> {
    pub title: E,
    pub body: E,
}
