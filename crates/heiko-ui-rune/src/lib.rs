//! heiko's cross-platform Rune interface.

pub mod bridge;
pub mod client_consent;
mod composer;
mod format;
mod inbox_controls;
mod issue_controls;
mod legacy_pages;
pub mod machines;
mod pairing_controls;
mod pending_changes;
mod plugin_page;
pub mod plugins;
mod sample;
pub mod screen_runner;
mod setup_controls;
pub mod shell;
pub mod state;
mod workspace_view;
pub use heiko_ui_kit_rune as kit;
pub use heiko_ui_tree_rune as tree;
pub use machines::{ComposerPopover, ShellOverlay, SyncedEdit};
pub use screen_runner::RuneScreenRunner;
pub use shell::{
    client_fields::Change as ClientTextFieldChange,
    handle_key,
    view,
};
pub use state::{
    ComposerImage,
    DesktopAction,
    InboxItem,
    MAX_BACK_STACK,
    ModelEntry,
    PendingSteer,
    PluginEntry,
    ProjectSummary,
    RepoEntry,
    RunAlert,
    RunId,
    RunStatus,
    RunSummary,
    RuneShellState,
    SLASH_COMMANDS,
    ShellAction,
    ShellEvent,
    ShellLayout,
    ShellRoute,
    SlashCommand,
    SpineStep,
    SpineStepState,
    SteeringDelivery,
    TranscriptItem,
};
#[cfg(test)]
pub(crate) use workspace_view as workspace_screen;
