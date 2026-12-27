//! heiko-agents' host half (ADR 0030).

use std::sync::Arc;

use heiko_ui_data::theme::Tone;
use heiko_ui_plugin::{CatalogEntry, HostHalf, Note, PluginInfo, ScopedHostCx};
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

    async fn project_data(
        &self,
        host: &Agents,
        project: &heiko_ui_plugin::ProjectCtx,
        _cx: &ScopedHostCx,
    ) -> crate::OfProject {
        use heiko_ui_plugin::agents::Directory;
        let agent = host
            .roster()
            .list()
            .into_iter()
            .find(|profile| profile.id.scope() == project.id)
            .map(|profile| profile.name.as_str().to_owned());
        crate::OfProject { agent }
    }

    async fn resume(&self, host: &Agents, cx: &ScopedHostCx) {
        host.bind(cx).await;
    }

    /// What the interface asks: an agent made, more allowed today, an
    /// agent paused or resumed, a command sent to it. Making one answers
    /// `{ "agent": name, "id": id }`.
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
        provide.offer(
            heiko_ui_plugin::services::names::AGENT_DIRECTORY,
            Arc::new(host.roster().clone())
                as Arc<dyn heiko_ui_plugin::agents::Directory>,
        );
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
        actor: crate::AgentId,
        command: heiko_ui_plugin::agents::Command,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let agents = self.upgrade().ok_or("heiko is closing")?;
            if heiko_ui_plugin::agents::Directory::lookup(
                agents.roster(),
                actor,
            )
            .is_none()
            {
                return Err("unknown agent".to_owned());
            }
            agents.command(actor, command).await
        })
    }
}

impl Agents {
    async fn command(
        &self,
        agent: crate::AgentId,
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
                    "action":s.action,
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
                                "action":s.action,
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
