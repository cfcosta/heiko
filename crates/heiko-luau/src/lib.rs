//! Shared Luau VM sandbox, JSON/value marshalling, tool/decider/inference
//! host bridge, and script execution engine used by both
//! `heiko-codemode-host` and `heiko-luau-plugins-host`.

pub mod actor;
pub mod bytecode;
pub mod decide;
mod engine;
pub mod host;
pub mod inference;
pub mod inference_budget;
pub mod json;
pub mod lex;
pub mod module;
pub mod options;
pub mod pure;
pub mod search;
pub mod signature;
pub mod toml;
pub mod value;
pub mod vm;

pub use bytecode::{BytecodeCache, compile, compile_module};
pub use engine::{
    MAX_OUTPUT_BYTES,
    MEMORY_LIMIT,
    Request,
    YIELD_EVERY,
    error_text,
    install_pure_globals,
    run,
};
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
use heiko_codemode::{image, inference_trace, live, result, store};
pub use host::{
    ArtifactHandle,
    Host,
    Namespace,
    ToolCall,
    ToolEntry,
    ToolReply,
};
pub use module::Definition;
pub use options::{Options, Source, SourceError};
pub use signature::describe;
pub use tokio_util::sync::CancellationToken;
