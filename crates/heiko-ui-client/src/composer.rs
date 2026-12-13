//! Public props for the replaceable composer field component.

use serde::{Deserialize, Serialize};

/// Which surface hosts the composer field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    NewRun,
    Run,
    Preview,
}

/// Public inputs passed to a `Point::Composer` component.
///
/// The draft text itself stays in local native edit state and CRDT storage and
/// is never exposed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldProps {
    pub compact: bool,
    pub mode: Mode,
}
