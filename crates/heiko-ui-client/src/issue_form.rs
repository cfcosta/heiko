//! Read-only issue editor state and its route-local controls.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Loading,
    ChooseDraft,
    Editing,
    Saving,
    Conflict,
    Denied,
    Rejected,
    NeedsReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub session: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub instance: String,
    pub revision: String,
    pub issue: String,
    pub phase: Phase,
    pub drafts: Vec<Draft>,
    pub can_save: bool,
    pub latest_title: Option<String>,
    pub latest_description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ChooseDraft { session: String },
    Cancel {},
    Save {},
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub instance: String,
    pub revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::ChooseDraft { session } => {
                self.phase == Phase::ChooseDraft
                    && self.drafts.iter().any(|draft| &draft.session == session)
            }
            Action::Cancel {} => self.phase != Phase::Saving,
            Action::Save {} => self.can_save,
        };
        allowed.then(|| Binding {
            instance: self.instance.clone(),
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}
