//! Rune renderer for [`heiko_ui_plugin::tree::Node`] trees (ADR 0045, ADR 0055, ADR 0060, ADR 0064).

pub mod client;
pub mod prose;
mod render;
mod style;
mod widgets;

pub use heiko_ui_plugin::tree::{
    Act,
    BarLabel,
    BarsLook,
    BoardCard,
    BoardColumn,
    ButtonSize,
    FOLDED_ROWS,
    GapSize,
    GraphNode,
    ImageSpec,
    KeyValue,
    Kind,
    MAX_CHILDREN,
    MAX_DEPTH,
    Node,
    Segment,
    State,
    StepState,
    Tab,
    TerminalSpec,
    TickerSpec,
    Tone,
    draft_key,
    open_key,
    tab_key,
};
pub use render::{
    Draw,
    Fetches,
    ImageHook,
    InputHook,
    InputSpec,
    KeysHook,
    KeysSpec,
    OnAct,
    OnKey,
    OnSubmit,
    TerminalHook,
    TickerHook,
    board_fits,
    draw_node,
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
