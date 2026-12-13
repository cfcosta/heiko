//! Actions for one currently previewed inbox item.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub title: String,
    pub caption: String,
    pub can_open_run: bool,
    pub has_reply: bool,
    pub can_send: bool,
    pub answers: Vec<Answer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub id: String,
    pub label: String,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Back {},
    OpenRun {},
    Send {},
    Answer { id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub revision: String,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::Back {} => true,
            Action::OpenRun {} => self.can_open_run,
            Action::Send {} => self.has_reply,
            Action::Answer { id } => {
                self.answers.iter().any(|answer| &answer.id == id)
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        (self.can_send || !matches!(binding.action, Action::Send {}))
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}
