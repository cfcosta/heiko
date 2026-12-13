//! Read-only creation status and exact actions for the project picker.

use serde::{Deserialize, Serialize};

pub const OVERLAY: &str = "project-create";
pub const NAME_EDITOR_SLOT: &str = "native/project-create-name";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Editing,
    Saving,
    Rejected,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub open: bool,
    pub phase: Phase,
    pub valid_name: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Cancel,
    Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub revision: String,
    pub action: Action,
}

impl View {
    /// Invalid or disabled actions can be drawn, but activation still checks
    /// the current window, submission version, and live connection.
    pub fn bind(&self, action: Action) -> Binding {
        Binding {
            revision: self.revision.clone(),
            action,
        }
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.open
            && self.revision == binding.revision
            && match binding.action {
                Action::Cancel => self.phase != Phase::Saving,
                Action::Submit => {
                    self.valid_name
                        && matches!(
                            self.phase,
                            Phase::Editing | Phase::Rejected
                        )
                }
            }
    }
}
