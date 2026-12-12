//! Private page bindings carried only on a negotiated client connection.

use serde::{Deserialize, Serialize};

use super::ViewKey;
use crate::tree::Node;

/// Reserved action name in the private phone tree. The payload is an opaque
/// token issued for this connection and view.
pub const HANDLE_ACTION: &str = "heiko.legacy_page_handle";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Bind {
        correlation: u64,
        key: ViewKey,
        base: String,
    },
    Invoke {
        correlation: u64,
        key: ViewKey,
        handle: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub key: ViewKey,
    pub answer: Answer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Answer {
    Bound { base: String, tree: Node },
    Unavailable,
    Accepted,
}
