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
        cx: &ScopedHostCx,
        settings: &Settings,
    ) -> PluginInfo {
        self.refresh(host, cx, settings).await.0
    }

    async fn refresh(
        &self,
        host: &Agents,
        cx: &ScopedHostCx,
        _settings: &Settings,
    ) -> (PluginInfo, Overview) {
        let overview = self.data(host, cx).await;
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
        let info = PluginInfo {
            description,
            entries: overview.agents.iter().map(entry_row).collect(),
            ..Default::default()
        };
        (info, overview)
    }

    async fn data(&self, host: &Agents, _cx: &ScopedHostCx) -> Overview {
        host.overview().await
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
        // Sibling plugins can hold this service without a reference cycle.
        let runtime = Arc::new(host.downgrade());
        provide.offer(
            heiko_ui_plugin::services::names::AGENT_KEYS,
            runtime.clone() as Arc<dyn heiko_ui_plugin::agents::KeyWriter>,
        );
        provide.offer(
            heiko_ui_plugin::services::names::AGENTS,
            runtime as Arc<dyn heiko_ui_plugin::agents::AgentsControl>,
        );
    }
}

impl heiko_ui_plugin::agents::KeyWriter for WeakAgents {
    fn edit(
        &self,
        agent: crate::AgentId,
        name: crate::SecretName,
        edit: heiko_ui_plugin::agents::KeyEdit,
    ) -> heiko_ui_plugin::registry::HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            self.upgrade()
                .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?
                .edit_key(agent, name, edit)
                .await
        })
    }
}

impl heiko_ui_plugin::agents::AgentsControl for WeakAgents {
    fn inbox(
        &self,
        agent: crate::AgentId,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        anyhow::Result<Option<heiko_agent::tool::RunId>>,
    > {
        Box::pin(async move {
            let agents = self
                .upgrade()
                .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?;
            Ok(agents
                .saved_chat(agent)
                .await?
                .map(|id| heiko_agent::tool::RunId(id.into())))
        })
    }

    fn seats(
        &self,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        anyhow::Result<Vec<heiko_agent::tool::RunId>>,
    > {
        Box::pin(async move {
            let agents = self
                .upgrade()
                .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?;
            agents.seats().await
        })
    }

    fn admit<'a>(
        &'a self,
        actor: heiko_ui_plugin::agents::Actor,
        run: &'a str,
        request: heiko_ui_plugin::host::RequestId,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            self.upgrade()
                .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?
                .admit(actor, run, request)
                .await
        })
    }

    fn request_repository(
        &self,
        agent: crate::AgentId,
        request: heiko_ui_plugin::agents::work::RepositoryRequest,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        anyhow::Result<crate::NoticeId>,
    > {
        Box::pin(async move {
            self.upgrade()
                .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?
                .request_repository(agent, request)
                .await
        })
    }

    fn admit_change(
        &self,
        agent: crate::AgentId,
        work: heiko_ui_plugin::agents::work::Assignment,
    ) -> heiko_ui_plugin::registry::HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            self.upgrade()
                .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?
                .admit_change(agent, work)
                .await
        })
    }

    fn executor(
        &self,
        agent: crate::AgentId,
        run: heiko_agent::tool::RunId,
    ) -> anyhow::Result<Box<dyn heiko_ui_plugin::agents::work::Execute>> {
        let agents = self
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?;
        Ok(agents.executor(agent, run))
    }

    fn supervisor(
        &self,
        agent: crate::AgentId,
        run: heiko_agent::tool::RunId,
        inbox: heiko_agent::tool::RunId,
    ) -> anyhow::Result<Box<dyn heiko_ui_plugin::agents::work::Supervise>> {
        let agents = self
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?;
        Ok(agents.supervisor(agent, run, inbox))
    }

    fn before_checkout_resume<'a>(
        &'a self,
        agent: crate::AgentId,
        run: &'a heiko_agent::tool::RunId,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.upgrade()
                .ok_or_else(|| anyhow::anyhow!("heiko is closing"))?
                .before_resume(agent, run)
                .await
        })
    }

    fn home(&self, actor: crate::AgentId) -> Option<std::path::PathBuf> {
        self.upgrade()?.roster().home(actor)
    }

    fn server_access(
        &self,
        actor: crate::AgentId,
    ) -> Option<heiko_ui_plugin::agents::ServerAccess> {
        self.upgrade()?.server_access(actor)
    }
    fn call<'a>(
        &'a self,
        actor: heiko_ui_plugin::agents::Actor,
        step: Option<heiko_ui_plugin::agents::apps::Step>,
        command: heiko_ui_plugin::agents::Command,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let agents = self.upgrade().ok_or("heiko is closing")?;
            if heiko_ui_plugin::agents::Directory::lookup(
                agents.roster(),
                actor.id,
            )
            .is_none()
            {
                return Err("unknown agent".to_owned());
            }
            agents.command(actor, step, command).await
        })
    }
}

/// A teammate can address another by name without receiving its identity
/// or any of its grants.
#[derive(serde::Serialize)]
struct Peer {
    name: heiko_ui_plugin::AgentName,
    purpose: heiko_ui_plugin::agents::Purpose,
}

impl Agents {
    async fn command(
        &self,
        actor: heiko_ui_plugin::agents::Actor,
        step: Option<heiko_ui_plugin::agents::apps::Step>,
        command: heiko_ui_plugin::agents::Command,
    ) -> Result<Value, String> {
        use heiko_ui_plugin::agents::{Command, Directory};
        use serde_json::json;
        let agent = actor.id;
        Ok(match command {
            Command::Program(request) => self
                .program_command(agent, request)
                .await
                .map_err(|e| format!("{e:#}"))?,
            Command::Workspace(request) => self
                .registry()
                .workspace_command(agent, request)
                .await
                .map_err(|e| format!("{e:#}"))?,
            Command::App(request) => self
                .app_command(actor, step, request)
                .await
                .map_err(|e| format!("{e:#}"))?,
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
                let notices =
                    self.waiting(agent).await.map_err(|e| format!("{e:#}"))?;
                // A request is visible to the agent, its local listing is not.
                Value::Array(notices.into_iter().map(|notice| match &notice.kind {
                    crate::NoticeKind::Repository { request } => json!({
                        "id":notice.id, "at":notice.at, "kind":"repository", "text":notice.text,
                        "request":{"repo":request.repo}
                    }),
                    _ => json!(notice),
                }).collect())
            }
            Command::Peers {} => {
                let peers = self
                    .roster()
                    .list()
                    .into_iter()
                    .filter(|peer| peer.id != agent)
                    .map(|peer| Peer {
                        name: peer.name,
                        purpose: peer.purpose,
                    })
                    .collect::<Vec<_>>();
                json!(peers)
            }
            Command::Create { name, purpose } => {
                let profile = self
                    .create_agent(name, purpose, Default::default(), None)
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                json!({
                    "agent": profile.name,
                    "id": profile.id,
                    "purpose": profile.purpose,
                })
            }
            Command::Send { to, text } => {
                self.send(actor, to.as_str(), &text).await?;
                json!({"ok":true})
            }
            Command::Handoff {
                to,
                key,
                brief,
                app,
            } => self
                .handoff(actor, to.as_str(), key, brief, app)
                .await
                .map_err(|e| format!("{e:#}"))?,
            Command::Reply { request, summary } => {
                self.send_answer(actor, request, summary)
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                json!({"submitted":true})
            }
            Command::Receipt { key } => self
                .receipt(agent, &key)
                .await
                .map_err(|e| format!("{e:#}"))?,
            Command::Schedule { plan } => {
                let made = self.schedule(agent, plan).await?;
                let s = made.scheduled;
                json!({
                    "replaced":made.replaced,
                    "name":s.name,
                    "action":s.timer.action,
                    "label":s.timer.when.label(),
                    "next_local":self.local_time(s.timer.next),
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
                            "name": s.name,
                            "action": s.timer.action,
                            "label": s.timer.when.label(),
                            "next_local": self.local_time(s.timer.next),
                            "note": s.timer.note,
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
