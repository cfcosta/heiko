//! Commands available to a plugin with `uses.agents` in a named agent's turn.
//! The caller comes from the host. An agent can address a peer only via `Send`.

use heiko_clock::ScheduleCadence;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentName, registry::HostFuture};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Notify {
        text: String,
    },
    Ask {
        question: String,
        #[serde(default)]
        choices: Vec<String>,
    },
    Waiting {},
    HopsOf {
        input: String,
    },
    Send {
        to: AgentName,
        text: String,
        hops: u64,
    },
    Schedule {
        plan: Value,
    },
    Scheduled {},
    Unschedule {
        name: String,
    },
}

pub trait AgentsControl: Send + Sync {
    fn call<'a>(
        &'a self,
        actor: &'a AgentName,
        command: Command,
    ) -> HostFuture<'a, Result<Value, String>>;
}

/// What a due timer does. A notification never creates a model turn.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TimerAction {
    #[default]
    Wake,
    Notify,
}

/// Persisted timer, also used by the local UI and the plugin bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheduled {
    pub name: String,
    pub note: String,
    pub when: When,
    pub action: TimerAction,
    /// Next occurrence as epoch seconds.
    pub next: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    Once,
    Repeat(ScheduleCadence),
}

impl When {
    /// How often, in a few words: `once`, `every 15m`, `09:00 Mon Fri`.
    pub fn label(&self) -> String {
        match self {
            When::Once => "once".to_owned(),
            When::Repeat(cadence) => cadence.label(),
        }
    }
}
