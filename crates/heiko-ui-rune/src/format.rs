//! Re-exports toolkit-free formatting helpers from [`heiko_ui_shell::format`]
//! plus `RuneShellState` convenience wrappers.

pub(crate) use heiko_ui_shell::format::{
    attention_summary,
    format_retry_label,
    format_stop_notice,
    format_tokens,
    resolve_run_repository_names,
};

use crate::state::{RuneShellState, ShellLayout};

pub(crate) fn content_width(s: &RuneShellState, layout: ShellLayout) -> f32 {
    heiko_ui_shell::format::content_width_for(
        s.screen_width(),
        layout.is_phone(),
    )
}

pub(crate) fn plugin_page_width(
    s: &RuneShellState,
    layout: ShellLayout,
    framed: bool,
) -> f32 {
    heiko_ui_shell::format::plugin_page_width_for(
        s.screen_width(),
        layout.is_phone(),
        framed,
    )
}
