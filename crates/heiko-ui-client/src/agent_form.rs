//! Public New Agent form projection and route-local action bindings.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const BUNDLED_PACKAGE: &str = "heiko-default-root";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Editing,
    Pending,
    WaitingForChat,
    Rejected,
    NeedsReview,
    Detached,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub instance: String,
    pub revision: String,
    pub phase: Phase,
    pub connected: bool,
    pub name: String,
    pub purpose: String,
    pub candidate_name: String,
    pub name_taken: bool,
    pub models: Vec<String>,
    pub model: String,
    pub model_unavailable: bool,
    pub servers: Vec<String>,
    pub selected_servers: BTreeSet<String>,
    pub daily_cap: String,
    pub window_secs: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Start {},
    Cancel {},
    Model { id: String },
    Cap { value: String },
    Window { value: String },
    Server { name: String },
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
            Action::Start {} => {
                self.connected
                    && !self.model_unavailable
                    && !self.name_taken
                    && !self.candidate_name.is_empty()
                    && matches!(self.phase, Phase::Editing | Phase::Rejected)
                    && !self.purpose.trim().is_empty()
            }
            Action::Cancel {} => true,
            Action::Model { id } => self.models.contains(id),
            Action::Cap { value } => {
                matches!(
                    value.as_str(),
                    "250000" | "500000" | "1000000" | "2000000" | "5000000"
                )
            }
            Action::Window { value } => {
                matches!(value.as_str(), "10" | "30" | "60" | "300")
            }
            Action::Server { name } => self.servers.contains(name),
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
