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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldProps {
    pub compact: bool,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<crate::composer_media::View>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<crate::composer_model::View>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slash: Option<crate::composer_slash::View>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<crate::composer_context::View>,
}
