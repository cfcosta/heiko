//! Only the host interprets a program's declared connections. The team
//! catalog contains a separate, closed set of presentation fields.

use std::collections::BTreeMap;

use heiko_clock::{Clock, Interval, ScheduleCadence};
use heiko_ui_plugin::agents::{TimerAction, apps::AppId, github};
use serde::{Deserialize, Serialize};

use super::Declaration;
use crate::{poll::Polled, resource::Watched, state::Kept};

/// What a poll trigger calls on each interval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PollSource {
    /// A read-only snapshot of an app in this agent's own workspace.
    App(AppId),
    /// One pull request, issue, or collection feed in a repository granted for GitHub reads.
    Github(Box<github::Read>),
    /// A tool call, with optional JSON arguments.
    Tool {
        name: String,
        args: Option<serde_json::Value>,
    },
}

/// A poll has one source and one bounded interval. Only this variant can
/// be scheduled for polling or held in the poll cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Poll<A = TimerAction> {
    pub every: Interval,
    pub poll: PollSource,
    pub action: A,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    pub server: String,
    pub uri: String,
}

/// What wakes an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    /// Every interval (`every = "15m"`), or at a local time
    /// (`at = "09:00"`) on some days of the week.
    Schedule(ScheduleCadence),
    /// `/<command> args` in any composer.
    Command {
        command: String,
        hint: Option<String>,
    },
    /// Observe a source periodically to wake on items or post a notice.
    Poll(Poll),
    /// An MCP server's resource, through `resources/subscribe`.
    Mcp(Resource),
    /// Another agent's messages.
    Message,
}

/// The durable plan for a tested program. Bind on activation and restore.
/// A changed declaration starts with a fresh cursor. A code-only change
/// can keep the IDs already seen and the due time already promised.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cursors {
    pub schedules: BTreeMap<String, Due>,
    pub polls: BTreeMap<String, Polled>,
    pub resources: BTreeMap<String, Watched>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Due {
    pub cadence: ScheduleCadence,
    pub next: i64,
}

impl Kept {
    pub(crate) fn configure(
        &mut self,
        triggers: &[Declaration],
        clock: &dyn Clock,
    ) -> anyhow::Result<()> {
        let now = clock.now();
        let previous = &mut self.cursors;
        let mut plan = Cursors::default();
        for Declaration { name, kind } in triggers {
            anyhow::ensure!(
                !self.scheduled.contains_key(name.as_str()),
                "A timer named `{name}` already exists. Choose another trigger name."
            );
            match kind {
                Rule::Schedule(cadence) => {
                    let timer = match previous
                        .schedules
                        .remove(name)
                        .filter(|d| &d.cadence == cadence)
                    {
                        Some(due) => due,
                        None => Due {
                            cadence: cadence.clone(),
                            next: cadence
                                .next(clock, now, now)
                                .map_err(anyhow::Error::msg)?,
                        },
                    };
                    plan.schedules.insert(name.clone(), timer);
                }
                Rule::Poll(poll) => {
                    let poll = previous
                        .polls
                        .remove(name)
                        .filter(|p| p.matches(poll))
                        .unwrap_or_else(|| Polled::new(poll.clone()));
                    plan.polls.insert(name.clone(), poll);
                }
                Rule::Mcp(resource) => {
                    let resource = previous
                        .resources
                        .remove(name)
                        .filter(|r| &r.kind == resource)
                        .unwrap_or_else(|| Watched::new(resource.clone()));
                    plan.resources.insert(name.clone(), resource);
                }
                Rule::Command { .. } | Rule::Message => {}
            }
        }
        self.cursors = plan;
        Ok(())
    }
}
