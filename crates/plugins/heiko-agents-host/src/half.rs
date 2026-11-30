//! heiko-agents' host half (ADR 0030).

use std::sync::Arc;

use heiko_agent::{launch::Launcher, plugin::Plugin};
use heiko_agents::{Act, AgentsUi, Overview, Settings, Status};
use heiko_ui_data::theme::Tone;
use heiko_ui_plugin::{
    CatalogEntry,
    HostCx,
    HostHalf,
    ModelPick,
    Note,
    PluginInfo,
    RepoCtx,
    RunCtx,
};
use serde_json::Value;

use crate::{Agents, agents::WeakAgents};

/// heiko-agents on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct AgentsHost;

impl HostHalf for AgentsHost {
    type Plugin = AgentsUi;
    type Host = Agents;

    /// Autonomous-agent tools live in the built-in Luau plugin
    /// `plugins/heiko-agents-tools` (ADR 0071), reaching this host via
    /// `services::names::AGENTS`.
    async fn agent_plugins(
        &self,
        _host: &Agents,
        _run: &RunCtx,
        _settings: &Settings,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        Ok(Vec::new())
    }

    /// An agent's commands, and its stdio MCP servers, run in its
    /// sandbox; without `bwrap` there is none, and its runs have no
    /// its command tools (the host leaves them out).
    async fn launcher(
        &self,
        host: &Agents,
        repo: &RepoCtx,
        _settings: &Settings,
    ) -> Option<Arc<dyn Launcher>> {
        host.sandbox(&repo.name, &repo.checkout)
            .map(|sandbox| Arc::new(sandbox) as Arc<dyn Launcher>)
    }

    /// The person's messages to an agent go to its model and effort,
    /// unless they pick others.
    async fn conversation_model(
        &self,
        host: &Agents,
        repo: &RepoCtx,
    ) -> Option<ModelPick> {
        let settings = host.settings_of(&host.agent_at(&repo.checkout)?);
        Some(ModelPick {
            model: settings.model(),
            effort: settings.effort().to_owned(),
        })
    }

    async fn catalog(
        &self,
        host: &Agents,
        _cx: &HostCx,
        _settings: &Settings,
    ) -> PluginInfo {
        let overview = host.overview().await;
        let description = match overview.agents.len() {
            0 => "Agents, each a conversation of its own: none yet".to_owned(),
            1 => "Agents, each a conversation of its own: 1".to_owned(),
            n => format!("Agents, each a conversation of its own: {n}"),
        };
        PluginInfo {
            description,
            entries: overview.agents.iter().map(entry_row).collect(),
            ..Default::default()
        }
    }

    async fn data(&self, host: &Agents, _cx: &HostCx) -> Overview {
        host.overview().await
    }

    async fn resume(&self, host: &Agents, cx: &HostCx) {
        host.bind(cx);
    }

    /// What the interface asks: an agent made, more allowed today, an
    /// agent paused or resumed, a command sent to it. Making one answers
    /// `{ "repo": name }`.
    async fn act(
        &self,
        host: &Agents,
        action: Value,
        _cx: &HostCx,
    ) -> anyhow::Result<Option<Value>> {
        host.act(serde_json::from_value::<Act>(action)?).await
    }

    fn provide(
        &self,
        host: &Agents,
        provide: &mut heiko_ui_plugin::services::Provide<'_>,
    ) {
        // Offered weakly so sibling host halves (such as
        // `heiko-luau-plugins-host`, which in turn provides `AGENT_POLICY`
        // to `Agents`) never form a reference cycle past host drop.
        provide.offer(
            heiko_ui_plugin::services::names::AGENTS,
            Arc::new(host.downgrade())
                as Arc<dyn heiko_ui_plugin::agents::AgentsControl>,
        );
    }
}

impl heiko_ui_plugin::agents::AgentsControl for WeakAgents {
    fn overview<'a>(
        &'a self,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            match self.upgrade() {
                Some(agents) => {
                    heiko_ui_plugin::agents::AgentsControl::overview(&agents)
                        .await
                }
                None => Value::Null,
            }
        })
    }

    fn notify<'a>(
        &'a self,
        agent: &'a str,
        text: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Err("heiko is closing".into());
            };
            heiko_ui_plugin::agents::AgentsControl::notify(&agents, agent, text)
                .await
        })
    }

    fn asked<'a>(
        &'a self,
        agent: &'a str,
        question: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Option<String>> {
        Box::pin(async move {
            let agents = self.upgrade()?;
            heiko_ui_plugin::agents::AgentsControl::asked(
                &agents, agent, question,
            )
            .await
        })
    }

    fn ask<'a>(
        &'a self,
        agent: &'a str,
        question: &'a str,
        choices: Vec<String>,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Err("heiko is closing".into());
            };
            heiko_ui_plugin::agents::AgentsControl::ask(
                &agents, agent, question, choices,
            )
            .await
        })
    }

    fn waiting<'a>(
        &'a self,
        agent: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            match self.upgrade() {
                Some(agents) => {
                    heiko_ui_plugin::agents::AgentsControl::waiting(
                        &agents, agent,
                    )
                    .await
                }
                None => serde_json::json!([]),
            }
        })
    }

    fn hops_of<'a>(
        &'a self,
        input: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<u64, String>> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Err("heiko is closing".into());
            };
            heiko_ui_plugin::agents::AgentsControl::hops_of(&agents, input)
                .await
        })
    }

    fn send_message<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
        text: &'a str,
        hops: u64,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Err("heiko is closing".into());
            };
            heiko_ui_plugin::agents::AgentsControl::send_message(
                &agents, from, to, text, hops,
            )
            .await
        })
    }

    fn schedule<'a>(
        &'a self,
        agent: &'a str,
        plan: Value,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Err("heiko is closing".into());
            };
            heiko_ui_plugin::agents::AgentsControl::schedule(
                &agents, agent, plan,
            )
            .await
        })
    }

    fn scheduled<'a>(
        &'a self,
        agent: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            match self.upgrade() {
                Some(agents) => {
                    heiko_ui_plugin::agents::AgentsControl::scheduled(
                        &agents, agent,
                    )
                    .await
                }
                None => serde_json::json!({ "items": [] }),
            }
        })
    }

    fn unschedule<'a>(
        &'a self,
        agent: &'a str,
        name: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, bool> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return false;
            };
            heiko_ui_plugin::agents::AgentsControl::unschedule(
                &agents, agent, name,
            )
            .await
        })
    }

    fn act<'a>(
        &'a self,
        action: Value,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Option<Value>, String>>
    {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Err("heiko is closing".into());
            };
            heiko_ui_plugin::agents::AgentsControl::act(&agents, action).await
        })
    }
}

impl heiko_ui_plugin::agents::AgentsControl for Agents {
    fn overview<'a>(
        &'a self,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            serde_json::to_value(Agents::overview(self).await)
                .unwrap_or(Value::Null)
        })
    }

    fn notify<'a>(
        &'a self,
        agent: &'a str,
        text: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            Agents::notify(self, agent, text)
                .await
                .map(|_| ())
                .map_err(|error| format!("{error:#}"))
        })
    }

    fn asked<'a>(
        &'a self,
        agent: &'a str,
        question: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Option<String>> {
        Box::pin(async move { Agents::asked(self, agent, question).await })
    }

    fn ask<'a>(
        &'a self,
        agent: &'a str,
        question: &'a str,
        choices: Vec<String>,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<String, String>> {
        Box::pin(async move {
            Agents::ask(self, agent, question, choices)
                .await
                .map_err(|error| format!("{error:#}"))
        })
    }

    fn waiting<'a>(
        &'a self,
        agent: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            let waiting = Agents::waiting(self, agent).await;
            serde_json::to_value(waiting)
                .unwrap_or_else(|_| serde_json::json!([]))
        })
    }

    fn hops_of<'a>(
        &'a self,
        input: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<u64, String>> {
        Box::pin(async move {
            Agents::hops_of(self, input)
                .await
                .map(|check| check.next_hops)
        })
    }

    fn send_message<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
        text: &'a str,
        hops: u64,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<(), String>> {
        Box::pin(async move { Agents::send(self, from, to, text, hops).await })
    }

    fn schedule<'a>(
        &'a self,
        agent: &'a str,
        plan: Value,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let plan: crate::Plan = serde_json::from_value(plan)
                .map_err(|error| error.to_string())?;
            let made = Agents::schedule(self, agent, plan).await?;
            let scheduled = &made.scheduled;
            Ok(serde_json::json!({
                "replaced": made.replaced,
                "name": scheduled.name,
                "label": scheduled.when.label(),
                "next_local": self.local_time(scheduled.next),
            }))
        })
    }

    fn scheduled<'a>(
        &'a self,
        agent: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            let list = Agents::scheduled(self, agent).await;
            let items: Vec<Value> = list
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "name": s.name,
                        "label": s.when.label(),
                        "next_local": self.local_time(s.next),
                        "note": s.note,
                    })
                })
                .collect();
            serde_json::json!({
                "now_local": self.local_time(self.now()),
                "max_scheduled": crate::MAX_SCHEDULED,
                "items": items,
            })
        })
    }

    fn unschedule<'a>(
        &'a self,
        agent: &'a str,
        name: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, bool> {
        Box::pin(async move { Agents::unschedule(self, agent, name).await })
    }

    fn act<'a>(
        &'a self,
        action: Value,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Option<Value>, String>>
    {
        Box::pin(async move {
            let act: Act = serde_json::from_value(action)
                .map_err(|error| error.to_string())?;
            Agents::act(self, act)
                .await
                .map_err(|error| format!("{error:#}"))
        })
    }
}

/// An agent as a row of the Plugins screen, with a word when it needs
/// the person.
fn entry_row(agent: &heiko_agents::Agent) -> CatalogEntry {
    let note = match &agent.status {
        Status::Broken { .. } => Some(Note::new("does not load", Tone::Danger)),
        Status::AtCap => Some(Note::new("at its cap", Tone::Warn)),
        Status::Paused => Some(Note::new("paused", Tone::Warn)),
        Status::Waiting | Status::Working => None,
    };
    CatalogEntry {
        name: agent.name.clone(),
        description: agent.purpose.clone(),
        note,
        ..Default::default()
    }
}
