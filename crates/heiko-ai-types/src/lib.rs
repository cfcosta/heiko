//! Pure AI data types shared across plugins, UI, and the inference client:
//! messages, model catalog/pricing, and request enums (`ReasoningEffort`,
//! `Speed`, `ToolDefinition`, `Lineage`) with zero HTTP/TLS/async dependencies.

pub use heiko_messages as message;
pub mod model;
pub mod providers;
pub mod request;

pub use request::{Lineage, ReasoningEffort, Settings, Speed, ToolDefinition};
