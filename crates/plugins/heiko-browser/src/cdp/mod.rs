//! Sans-IO Chrome DevTools Protocol (CDP) codec, state machine, and formatters.

pub mod ax;
pub mod machine;
pub mod net;
pub mod wire;

pub use ax::{
    AxRef,
    AxSnapshot,
    DEFAULT_MAX_LINES as DEFAULT_AX_MAX_LINES,
    format_ax_tree,
    format_ax_tree_indexed,
    format_ax_tree_indexed_with_limit,
    format_ax_tree_with_limit,
};
pub use machine::{
    AttachOutcome,
    CdpMachine,
    ConnectionState,
    Effect,
    MachineError,
    RequestFailure,
};
pub use net::{
    DEFAULT_MAX_ENTRIES as DEFAULT_NET_MAX_ENTRIES,
    format_net_entries,
    format_net_entries_with_limit,
};
pub use wire::{
    CdpError,
    CdpEvent,
    CdpRequest,
    CdpResponse,
    IncomingFrame,
    WireError,
    decode_frame,
    encode_request,
};
