//! Public navigation contract for the setup shell.

use serde::{Deserialize, Serialize};

use crate::route::SetupStep;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub step: SetupStep,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub current: SetupStep,
    pub revision: String,
    pub stages: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_stage: Option<usize>,
    pub providers: Vec<Choice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Start {},
    Select { step: SetupStep },
    Skip {},
    Cancel {},
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    current: SetupStep,
    revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::Start {} => matches!(self.current, SetupStep::Welcome),
            Action::Select { step } => self.providers.iter().any(|choice| {
                choice.step == *step && choice.disabled.is_none()
            }),
            Action::Skip {} => self.skip.is_some(),
            Action::Cancel {} => self.cancel.is_some(),
        };
        allowed.then(|| Binding {
            current: self.current.clone(),
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}
