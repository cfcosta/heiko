//! Pairing layout data and ordinary navigation. Native controls own trust.

use serde::{Deserialize, Serialize};

use crate::route::PairStep;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub step: PairStep,
    pub revision: String,
    pub has_native_controls: bool,
    pub can_back: bool,
    pub can_cancel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Scan {},
    Address {},
    Back {},
    Cancel {},
    Done {},
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    step: PairStep,
    revision: String,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let available = match action {
            Action::Scan {} => self.step == PairStep::Welcome,
            Action::Address {} => matches!(
                self.step,
                PairStep::Welcome | PairStep::Scan | PairStep::Unreachable
            ),
            Action::Back {} => self.can_back,
            Action::Cancel {} => self.can_cancel,
            Action::Done {} => self.step == PairStep::Paired,
        };
        available.then(|| Binding {
            action,
            step: self.step,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action).as_ref() == Some(binding)
    }
}
