//! Commands available to a plugin with `uses.agents` in a named agent's turn.
//! The caller comes from the host. An agent can address a peer only via `Send`.

use serde::Deserialize;
use serde_json::Value;

use crate::{AgentName, registry::HostFuture};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Notify {
        text: String,
    },
    Asked {
        question: String,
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
