//! Shared Luau VM sandbox, JSON/value marshalling, tool/decider/inference
//! host bridge, and script execution engine used by both `heiko-codemode`
//! and `heiko-luau-plugins`.

pub mod actor;
pub mod bytecode;
pub mod decide;
mod engine;
pub mod host;
pub mod image;
pub mod inference;
pub mod inference_budget;
pub mod inference_trace;
pub mod json;
pub mod lex;
pub mod live;
pub mod module;
pub mod options;
pub mod pure;
pub mod result;
pub mod search;
pub mod signature;
pub mod store;
pub mod toml;
pub mod value;
pub mod vm;

/// Plugin name recorded on codemode store and inference-trace records.
pub const PLUGIN: &str = "heiko-codemode";

pub use bytecode::{BytecodeCache, compile, compile_module};
pub use engine::{
    MAX_OUTPUT_BYTES,
    MEMORY_LIMIT,
    Request,
    error_text,
    install_pure_globals,
    run,
};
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
pub use result::{
    CallRow,
    CallStatus,
    Failure,
    FinalArtifact,
    Item,
    Outcome,
    Rendered,
};
pub use signature::describe;
pub use tokio_util::sync::CancellationToken;
