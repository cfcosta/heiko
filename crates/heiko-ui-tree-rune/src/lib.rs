//! Rune renderer for unified [`heiko_ui_client::plan::Node`] trees (ADR 0045, ADR 0055, ADR 0060, ADR 0064).

pub mod client;
pub mod prose;
mod style;

pub use heiko_ui_plugin::tree::{
    Act,
    KeyValue,
    MAX_CHILDREN,
    MAX_DEPTH,
    Node,
    State,
    StepState,
    Tone,
    draft_key,
    open_key,
    tab_key,
};
pub use style::{
    sp,
    state_color,
    state_name,
    state_symbol,
    to_rune_color,
    to_text_style,
    tone_color,
};
