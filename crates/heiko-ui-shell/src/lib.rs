//! Toolkit-agnostic shell state, controllers, projections, and Luau UI bridge
//! helpers for Heiko.
//!
//! This crate has zero dependencies on Rune (`rune`, `heiko-ui-kit-rune`,
//! `heiko-ui-tree-rune`).

pub mod effect;
pub mod format;
pub mod machines;
pub mod sample;
pub mod text_buffer;
pub mod types;

pub use effect::{FolderRequest, ShellEffect};
pub use machines::{
    ComposerPopover,
    EditBuffers,
    ShellOverlay,
    SyncedEdit,
    SyncedField,
    local_field,
};
pub use text_buffer::{EditBuffer, TextBuffer};
pub use types::{
    BuiltInSlashCommand,
    ComposerImage,
    ComposerMode,
    ComposerSave,
    DesktopAction,
    FetchedTreeCache,
    ForkIntent,
    PendingSteer,
    PrInput,
    ResolvedInboxItem,
    RunAlert,
    RunId,
    SLASH_COMMANDS,
    ShellAction,
    ShellEvent,
    ShellLayout,
    ShipPending,
    ShipRequest,
    SteeringDelivery,
    WaitingInboxRun,
    default_agent,
    inbox_plugin_resolution_id,
};

#[cfg(test)]
mod tests {
    #[test]
    fn heiko_ui_shell_has_zero_rune_dependencies() {
        let output = std::process::Command::new(env!("CARGO"))
            .args([
                "tree",
                "--offline",
                "--locked",
                "-p",
                "heiko-ui-shell",
                "-e",
                "normal",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for line in String::from_utf8(output.stdout).unwrap().lines() {
            let name = line.split_whitespace().next().unwrap();
            assert!(
                !matches!(
                    name,
                    "rune"
                        | "rune-core"
                        | "rune-edit"
                        | "rune-text"
                        | "rune-headless"
                        | "heiko-ui-kit-rune"
                        | "heiko-ui-tree-rune"
                        | "heiko-ui-rune"
                ),
                "heiko-ui-shell must not depend on Rune: {line}"
            );
        }
    }
}
