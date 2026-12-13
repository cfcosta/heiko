//! heiko's cross-platform Rune interface.

mod active_screen;
pub mod bridge;
pub mod client_consent;
mod issues_screen;
mod legacy_pages;
pub mod machines;
mod pairing_screen;
mod pending_changes;
pub mod plugins;
mod repos_plugins_screens;
mod review_screens;
mod sample;
pub mod screen_runner;
pub mod screens;
pub mod setup_screen;
pub mod shell;
pub mod state;

pub use shell::client_fields::Change as ClientTextFieldChange;
mod workspace_screen;

pub use heiko_ui_kit_rune as kit;
pub use heiko_ui_tree_rune as tree;
pub use machines::{ComposerPopover, ShellOverlay, SyncedEdit};
pub use screen_runner::{
    ElementSnapshot,
    RuneScreenRunner,
    RunnerCommand,
    RunnerResponse,
};
pub use shell::{handle_key, view};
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
    ShellCommand,
    ShellEvent,
    ShellLayout,
    ShellRoute,
    ShellStateSnapshot,
    SlashCommand,
    SpineStep,
    SpineStepState,
    SteeringDelivery,
    TranscriptItem,
};
