//! The public status of a native credential prompt and its private controls.

use serde::{Deserialize, Serialize};

use crate::binding::MountId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Offered,
    Editing,
    Retry,
    Saved,
    Rejected,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct View {
    pub target: String,
    pub phase: Phase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Request,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub ticket: MountId,
    pub action: Action,
}

/// Only the native window sees the ticket. It serializes `view` separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub ticket: MountId,
    pub view: View,
}

impl Offer {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match action {
            Action::Request => self.view.phase == Phase::Offered,
            Action::Cancel => matches!(
                self.view.phase,
                Phase::Offered | Phase::Editing | Phase::Retry
            ),
        };
        allowed.then_some(Binding {
            ticket: self.ticket,
            action,
        })
    }
}
