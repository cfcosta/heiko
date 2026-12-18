//! heiko's cross-platform Rune interface.

mod composer;
pub mod effect;
mod format;
pub mod machines;
mod plugin_draw;
pub mod plugins;
pub use heiko_ui_shell::sample;
pub mod screen_runner;
pub mod shell;
pub mod state;
pub mod text_buffer;
mod workspace_view;
pub use heiko_ui_kit_rune as kit;
pub use heiko_ui_state::route::Route;
pub use heiko_ui_tree_rune as tree;
pub use machines::{
    ComposerPopover,
    EditBuffers,
    ShellOverlay,
    SyncedEdit,
    SyncedField,
};
pub use screen_runner::RuneScreenRunner;
pub use shell::{handle_key, view};
pub use state::{
    BuiltInSlashCommand,
    ComposerImage,
    DesktopAction,
    PendingSteer,
    RunAlert,
    RunId,
    RuneShellState,
    SLASH_COMMANDS,
    ShellAction,
    ShellEvent,
    ShellLayout,
    SteeringDelivery,
};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use workspace_view as workspace_screen;
