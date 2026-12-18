//! Toolkit-free view data types shared by plugins, state, and frontends.

use serde::{Deserialize, Serialize};

/// Lifecycle state of a tool call card in a run transcript.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum ToolState {
    #[n(0)]
    Running,
    #[n(1)]
    Done {
        #[n(0)]
        summary: Option<String>,
    },
    #[n(2)]
    Failed(#[n(0)] String),
    /// A plugin refused the call. The reason went back to the model.
    #[n(3)]
    Blocked {
        #[n(0)]
        plugin: String,
        #[n(1)]
        reason: String,
    },
    /// The call ran, but a plugin wants a person to look at it.
    #[n(4)]
    Flagged {
        #[n(0)]
        plugin: String,
    },
}

/// What landing a finished fork on its parent would do, as the host
/// last worked it out, in the background.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Forecast {
    /// The changes it would land.
    #[n(0)]
    pub changes: usize,
    /// The files that would conflict.
    #[n(1)]
    pub conflicts: Vec<String>,
}
