//! Codemode (`docs/reference/codemode.md`): a tool whose input is a
//! Luau script. The script runs in a sandbox in the harness and calls
//! the run's other tools, and the decider, as functions: it chains calls, runs
//! them in parallel, and filters large results before the model reads
//! them.
//!
//! The shared Luau sandbox runtime lives in `heiko-luau` and is
//! re-exported here; [`plugin`] wires it to `ToolCtx::call` as the
//! [`Codemode`] plugin, and [`CodemodeHost`] is its host half (ADR 0030).

pub mod artifact_bridge;
mod half;
mod module_tests;
mod module_tools;
pub mod plugin;
pub mod repository_modules;

pub use half::{CodemodeHost, FAST_TIER_DIRECT_TOOLS};
// What a script returns, as the interface half reads it.
pub use heiko_codemode::{
    CallRow,
    CallStatus,
    Failure,
    FinalArtifact,
    Item,
    Outcome,
    PLUGIN,
    Rendered,
};
use heiko_codemode::{description, inference_trace, modules, promotion, store};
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
    YIELD_EVERY,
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
pub use plugin::{Codemode, CodemodeTool};
