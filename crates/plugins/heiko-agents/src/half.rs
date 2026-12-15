//! heiko-agents' host half (ADR 0030).

use std::sync::Arc;

use heiko_agent::{launch::Launcher, plugin::Plugin};
use heiko_ui_client::operation::create::Frozen;
use heiko_ui_data::theme::Tone;
use heiko_ui_plugin::{
    CatalogEntry,
    HostHalf,
    ModelPick,
    Note,
    PluginInfo,
    RepoCtx,
    RepoId,
    RunCtx,
    ScopedHostCx,
    agents::{CreationEvidence, CreationGuard},
    client_services::{Error as ClientError, Origin},
    registry::HostFuture,
};
use serde_json::Value;

use crate::{
    Act,
    Agents,
    AgentsUi,
    Overview,
    Settings,
    Status,
    agents::WeakAgents,
};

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
        let live_models = host.live_models();
        Some(ModelPick {
            model: settings.model_in(&live_models),
            effort: settings.effort().to_owned(),
        })
    }

    async fn catalog(
        &self,
        host: &Agents,
        _cx: &ScopedHostCx,
        _settings: &Settings,
    ) -> PluginInfo {
        let overview = host.overview().await;
        let description = match overview.agents.len() {
            0 => "Runs autonomous background agents, each with its own \
                  conversation — none yet."
                .to_owned(),
            1 => "Runs autonomous background agents, each with its own \
                  conversation — 1 configured."
                .to_owned(),
            n => format!(
                "Runs autonomous background agents, each with its own \
                 conversation — {n} configured."
            ),
        };
        PluginInfo {
            description,
            entries: overview.agents.iter().map(entry_row).collect(),
            ..Default::default()
        }
    }

    async fn data(&self, host: &Agents, _cx: &ScopedHostCx) -> Overview {
        host.overview().await
    }

    /// The agent `project` is, when its one repository is an agent's.
    async fn project_data(
        &self,
        host: &Agents,
        project: &heiko_ui_plugin::ProjectCtx,
        _cx: &ScopedHostCx,
    ) -> crate::OfProject {
        let agent = match project.repos.as_slice() {
            [repo] => host.agent_at(&repo.checkout),
            _ => None,
        };
        crate::OfProject { agent }
    }

    async fn resume(&self, host: &Agents, cx: &ScopedHostCx) {
        host.bind(cx);
    }

    /// What the interface asks: an agent made, more allowed today, an
    /// agent paused or resumed, a command sent to it. Making one answers
    /// `{ "repo": name }`.
    async fn act(
        &self,
        host: &Agents,
        action: Value,
        _cx: &ScopedHostCx,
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
    fn validate_creation(&self, request: &Frozen) -> Result<(), ClientError> {
        self.upgrade()
            .ok_or(ClientError::Unavailable)?
            .validate_creation(request)
            .map_err(|_| ClientError::Invalid)
    }

    fn create_confirmed<'a>(
        &'a self,
        origin: &'a Origin,
        request: &'a Frozen,
        guard: CreationGuard,
    ) -> HostFuture<'a, Result<RepoId, ClientError>> {
        Box::pin(async move {
            let agents = self.upgrade().ok_or(ClientError::Unavailable)?;
            agents
                .create_tracked(origin, request, move || guard())
                .await
                .map(|created| created.repository.id)
                .map_err(|_| ClientError::Unavailable)
        })
    }

    fn reconcile_confirmed_creation<'a>(
        &'a self,
        origin: &'a Origin,
        request: &'a Frozen,
        guard: CreationGuard,
    ) -> HostFuture<'a, Result<CreationEvidence, ClientError>> {
        Box::pin(async move {
            use crate::creation::Recovery;
            let agents = self.upgrade().ok_or(ClientError::Unavailable)?;
            let outcome = agents
                .reconcile_creation(origin, request, move || guard())
                .await
                .map_err(|_| ClientError::Unavailable)?;
            Ok(match outcome {
                Recovery::NotStarted => CreationEvidence::NotStarted,
                Recovery::Complete(created) => {
                    CreationEvidence::Complete(created.repository.id)
                }
                Recovery::Unknown | Recovery::Partial { .. } => {
                    CreationEvidence::Uncertain
                }
            })
        })
    }

    fn overview<'a>(
        &'a self,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Value::Null;
            };
            serde_json::to_value(Agents::overview(&agents).await)
                .unwrap_or(Value::Null)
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
            Agents::notify(&agents, agent, text)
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
        Box::pin(async move {
            let agents = self.upgrade()?;
            Agents::asked(&agents, agent, question).await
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
            Agents::ask(&agents, agent, question, choices)
                .await
                .map_err(|error| format!("{error:#}"))
        })
    }

    fn waiting<'a>(
        &'a self,
        agent: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return serde_json::json!([]);
            };
            let waiting = Agents::waiting(&agents, agent).await;
            serde_json::to_value(waiting)
                .unwrap_or_else(|_| serde_json::json!([]))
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
            Agents::hops_of(&agents, input)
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
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return Err("heiko is closing".into());
            };
            Agents::send(&agents, from, to, text, hops).await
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
            let plan: crate::Plan = serde_json::from_value(plan)
                .map_err(|error| error.to_string())?;
            let made = Agents::schedule(&agents, agent, plan).await?;
            let scheduled = &made.scheduled;
            Ok(serde_json::json!({
                "replaced": made.replaced,
                "name": scheduled.name,
                "label": scheduled.when.label(),
                "next_local": agents.local_time(scheduled.next),
            }))
        })
    }

    fn scheduled<'a>(
        &'a self,
        agent: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Value> {
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return serde_json::json!({ "items": [] });
            };
            let list = Agents::scheduled(&agents, agent).await;
            let items: Vec<Value> = list
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "name": s.name,
                        "label": s.when.label(),
                        "next_local": agents.local_time(s.next),
                        "note": s.note,
                    })
                })
                .collect();
            serde_json::json!({
                "now_local": agents.local_time(agents.now()),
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
        Box::pin(async move {
            let Some(agents) = self.upgrade() else {
                return false;
            };
            Agents::unschedule(&agents, agent, name).await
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
            let act: Act = serde_json::from_value(action)
                .map_err(|error| error.to_string())?;
            Agents::act(&agents, act)
                .await
                .map_err(|error| format!("{error:#}"))
        })
    }
}

/// An agent as a row of the Plugins screen, with a word when it needs
/// the person.
fn entry_row(agent: &crate::Agent) -> CatalogEntry {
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
