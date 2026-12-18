//! Re-exports toolkit-free UI state machines from [`heiko_ui_shell::machines`],
//! specialized to [`crate::text_buffer::RuneEdit`] for Rune edit buffers.

pub use heiko_ui_shell::machines::{
    ComposerPopover,
    ShellOverlay,
    SyncedField,
    local_field,
};

pub type SyncedEdit = heiko_ui_shell::SyncedEdit<crate::text_buffer::RuneEdit>;
pub type EditBuffers =
    heiko_ui_shell::EditBuffers<crate::text_buffer::RuneEdit>;
