//! heiko-agents' host half (ADR 0030).

use std::sync::Arc;

use heiko_agent::launch::Launcher;
use heiko_ui_data::theme::Tone;
use heiko_ui_plugin::{
    CatalogEntry,
    HostHalf,
    ModelPick,
    Note,
    PluginInfo,
    RepoCtx,
    ScopedHostCx,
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
    fn call<'a>(
        &'a self,
        actor: &'a heiko_ui_plugin::AgentName,
        command: heiko_ui_plugin::agents::Command,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            self.upgrade()
                .ok_or("heiko is closing")?
                .command(actor.as_str(), command)
                .await
        })
    }
}

impl Agents {
    async fn command(
        &self,
        agent: &str,
        command: heiko_ui_plugin::agents::Command,
    ) -> Result<Value, String> {
        use heiko_ui_plugin::agents::Command;
        use serde_json::json;
        Ok(match command {
            Command::Notify { text } => {
                self.notify(agent, &text)
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                json!({"ok":true})
            }
            Command::Asked { question } => {
                json!({"id":self.asked(agent,&question).await.map_err(|e|format!("{e:#}"))?})
            }
            Command::Ask { question, choices } => {
                let id = self
                    .ask(agent, &question, choices)
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                json!({"id":id})
            }
            Command::Waiting {} => {
                json!(self.waiting(agent).await.map_err(|e| format!("{e:#}"))?)
            }
            Command::HopsOf { input } => {
                json!({"hops":self.hops_of(&input).await?.next_hops})
            }
            Command::Send { to, text, hops } => {
                self.send(agent, to.as_str(), &text, hops).await?;
                json!({"ok":true})
            }
            Command::Schedule { plan } => {
                let plan =
                    serde_json::from_value(plan).map_err(|e| e.to_string())?;
                let made = self.schedule(agent, plan).await?;
                let s = made.scheduled;
                json!({
                    "replaced":made.replaced,
                    "name":s.name,
                    "label":s.when.label(),
                    "next_local":self.local_time(s.next),
                })
            }
            Command::Scheduled {} => {
                let items: Vec<_> = self
                    .scheduled(agent)
                    .await
                    .map_err(|e| format!("{e:#}"))?
                    .into_iter()
                    .map(|s| {
                        json!({
                            "name":s.name,
                            "label":s.when.label(),
                            "next_local":self.local_time(s.next),
                            "note":s.note,
                        })
                    })
                    .collect();
                json!({
                    "now_local":self.local_time(self.now()),
                    "max_scheduled":crate::MAX_SCHEDULED,
                    "items":items,
                })
            }
            Command::Unschedule { name } => {
                json!({"removed":self.unschedule(agent,&name).await.map_err(|e|format!("{e:#}"))?})
            }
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
