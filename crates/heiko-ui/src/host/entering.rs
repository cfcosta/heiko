//! Resolve the resources granted to one session.

use std::path::PathBuf;

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::{
    ProjectCtx,
    SessionOwner,
    agents::{Acting, Identity},
};

use super::*;

/// Who owns the session is independent of where its files live.
pub(super) struct Target {
    owner: Owner,
    pub(super) checkout: Option<Listed>,
}

enum Owner {
    Personal,
    Agent(Acting),
}

pub(super) struct Built {
    pub(super) agent: Agent,
    pub(super) run: heiko_ui_plugin::RunCtx,
    pub(super) workspace: PathBuf,
    pub(super) issue: Option<IssueId>,
    pub(super) plan: SessionPlan,
}

impl Built {
    pub(super) fn view(self, id: RunId, prompt: &Prompt) -> RunView {
        let mut view = RunView::new(
            id,
            crate::titles::placeholder(&prompt.text),
            "coder",
            &self.plan.choice.model,
        )
        .started("just now");
        view.project = self.run.project.id;
        view.checkout = self.run.checkout.map(|repo| repo.id);
        view.issue = self.issue.map(Into::into);
        if !prompt.text.trim().is_empty() {
            view.push_user(prompt.text.clone());
        }
        view.push_pictures(prompt.images.iter().map(Picture::of).collect());
        view.set_base_plan(&self.plan);
        view
    }
}

/// Resources granted to this session. A directory has no VCS hooks or
/// repository launcher. Its files and artifacts are still persistent.
pub(super) struct Resources {
    pub(super) dir: PathBuf,
    pub(super) services: Services,
    pub(super) plugins: Vec<Box<dyn Plugin>>,
}

impl Target {
    pub(super) fn personal(checkout: Option<Listed>) -> Self {
        Self {
            owner: Owner::Personal,
            checkout,
        }
    }

    pub(super) fn agent(profile: Identity, checkout: Option<Listed>) -> Self {
        Self {
            owner: Owner::Agent(profile.into()),
            checkout,
        }
    }

    pub(super) fn acting(&self) -> Option<&Acting> {
        match &self.owner {
            Owner::Agent(agent) => Some(agent),
            Owner::Personal => None,
        }
    }

    pub(super) fn context(&self) -> ProjectCtx {
        match &self.owner {
            Owner::Agent(agent) => agent.profile.context(),
            Owner::Personal => ProjectCtx::personal(),
        }
    }

    pub(super) fn origin(&self) -> SessionOrigin {
        SessionOrigin {
            owner: match &self.owner {
                Owner::Agent(agent) => SessionOwner::Agent(agent.profile.id),
                Owner::Personal => SessionOwner::Personal,
            },
            checkout: self.checkout.as_ref().map(|slot| slot.id.clone()),
        }
    }

    /// Bind the inbox to its persisted owner before sending anything
    /// to the model, history or connected clients.
    pub(super) fn deliver(
        &mut self,
        actor: heiko_ui_plugin::agents::Actor,
    ) -> anyhow::Result<()> {
        match &mut self.owner {
            Owner::Agent(acting) if acting.profile.id == actor.id => {
                acting.via = actor.via;
                Ok(())
            }
            _ => anyhow::bail!("Inbox and session have different owners"),
        }
    }

    fn services(&self, host: &Host) -> anyhow::Result<Services> {
        let services = Services::default();
        let Some(acting) = self.acting() else {
            return Ok(services);
        };
        let id = acting.profile.id;
        let access = host
            .provided(Services::default())
            .get::<Arc<dyn heiko_ui_plugin::agents::AgentsControl>>()
            .and_then(|control| control.server_access(id))
            .ok_or_else(|| anyhow::anyhow!("Unknown agent {id}"))?;
        Ok(services
            .offer(names::ACTOR, acting.clone())
            .offer(names::AGENT_SERVERS, access))
    }

    pub(super) async fn open(
        &self,
        host: &Host,
        run: &RunId,
    ) -> anyhow::Result<Resources> {
        use heiko_ui_plugin::RunCommands;
        let mut services = self.services(host)?;
        let name = run.storage_key();
        let Some(repo) = &self.checkout else {
            let dir = host.runs_dir().join(name);
            tokio::fs::create_dir_all(&dir).await?;
            return Ok(Resources {
                dir,
                services,
                plugins: Vec::new(),
            });
        };
        let repository = host.repository(repo).await?;
        let workspace = repository.run_workspace(name)?;
        host.attach_keep_push_commit_hook(run.clone(), &workspace.turns);
        if let Owner::Personal = self.owner {
            let commands = match host.launcher_of(repo).await {
                Some(launcher) => RunCommands::Through(
                    host.repo_launcher(repo, repository.as_ref(), launcher)
                        .await,
                ),
                None => RunCommands::Direct,
            };
            services = services.offer(names::RUN_COMMANDS, commands);
        }
        services = services
            .offer(names::TURN_HOOKS, workspace.turns)
            .offer(names::REPO_TREE, workspace.tree);

        Ok(Resources {
            dir: workspace.dir,
            services,
            plugins: workspace.plugins,
        })
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::agents::{Actor, AgentId, Hop, Identity};

    use super::Target;

    #[test]
    fn a_delivery_cannot_borrow_another_sessions_identity() {
        let owner = AgentId::allocate();
        let mut target = Target::agent(
            Identity {
                id: owner,
                name: "review".to_owned().try_into().unwrap(),
                purpose: "Review changes".to_owned().try_into().unwrap(),
                servers: Default::default(),
            },
            None,
        );
        let expected = Actor {
            id: owner,
            via: Some(Hop::FIRST),
        };
        target.deliver(expected).unwrap();
        assert!(target.deliver(Actor::direct(AgentId::allocate())).is_err());
        assert_eq!(target.acting().unwrap().actor(), expected);
    }
}
