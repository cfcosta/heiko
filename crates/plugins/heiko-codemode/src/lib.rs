//! Codemode (`docs/reference/codemode.md`): a tool whose input is a
//! Luau script, plus its UI cards and record folding.
//!
//! Without the `host` feature, only the interface half (`description`,
//! `format`, `printed`, `ui`, and the shared result/store/trace types
//! re-exported from `heiko-luau`) is compiled so clients can render cards
//! without linking host execution dependencies (ADR 0030).

#[cfg(feature = "host")]
pub mod artifact_bridge;
pub mod description;
pub mod format;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
pub mod infer_recursive;
#[cfg(feature = "host")]
pub mod plugin;
pub mod printed;
pub mod ui;
#[cfg(feature = "host")]
pub mod workspace_modules;

pub use description::PLUGIN;
#[cfg(feature = "host")]
pub use half::{CodemodeHost, FAST_TIER_DIRECT_TOOLS};
#[cfg(feature = "host")]
pub use heiko_luau::{
    ArtifactHandle,
    CancellationToken,
    Host,
    MAX_OUTPUT_BYTES,
    MEMORY_LIMIT,
    Namespace,
    Options,
    Request,
    Source,
    SourceError,
    ToolCall,
    ToolEntry,
    ToolReply,
    decide,
    describe,
    error_text,
    host,
    inference,
    inference_budget,
    install_pure_globals,
    json,
    options,
    run,
    search,
    signature,
    value,
};
pub use heiko_luau::{
    CallRow,
    CallStatus,
    Failure,
    FinalArtifact,
    Item,
    Outcome,
    Rendered,
    image,
    inference_trace,
    live,
    result,
    store,
};
#[cfg(feature = "host")]
pub use plugin::{Codemode, CodemodeTool};
pub use ui::CodemodeUi;
