//! heiko's cross-platform Rune interface.

mod composer;
mod format;
mod inbox_controls;
mod issue_controls;
pub mod machines;
mod pairing_controls;
mod plugin_page;
pub mod plugins;
mod sample;
pub mod screen_runner;
mod setup_controls;
pub mod shell;
pub mod state;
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
pub use shell::{
    client_fields::Change as ClientTextFieldChange,
    handle_key,
    view,
};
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
