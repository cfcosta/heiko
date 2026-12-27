//! Resolve the resources granted to one session.

use std::path::PathBuf;

use heiko_agent::plugin::Plugin;

use super::*;

/// A directory needs no repository or workspace adapter.
pub(super) enum Target {
    Agent(heiko_ui_plugin::agents::Acting),
    Directory(heiko_ui_plugin::ProjectCtx),
    Checkout(RepoSlot),
}

pub(super) struct Built {
    pub(super) agent: Agent,
    pub(super) run: heiko_ui_plugin::RunCtx,
    pub(super) registered: hosted::Registered,
    pub(super) workspace: PathBuf,
    pub(super) issue: Option<String>,
    pub(super) window: Option<u64>,
}

/// Resources granted to this session. A directory has no VCS hooks or
/// repository launcher. Its files and artifacts are still persistent.
pub(super) struct Resources {
    pub(super) dir: PathBuf,
    pub(super) services: Services,
    pub(super) plugins: Vec<Box<dyn Plugin>>,
}

impl Target {
    /// Bind the inbox to its persisted owner before sending anything
    /// to the model, history or connected clients.
    pub(super) fn deliver(
        &mut self,
        actor: heiko_ui_plugin::agents::Actor,
    ) -> anyhow::Result<()> {
        match self {
            Self::Agent(acting) if acting.profile.id == actor.id => {
                acting.via = actor.via;
                Ok(())
            }
            _ => anyhow::bail!("Inbox and session have different owners"),
        }
    }

    pub(super) async fn open(
        &self,
        host: &Host,
        run: &RunId,
    ) -> anyhow::Result<Resources> {
        let name = run.storage_key();
        let Self::Checkout(repo) = self else {
            let dir = host.runs_dir().join(name);
            tokio::fs::create_dir_all(&dir).await?;
            let services = Services::default()
                .offer(names::RUN_COMMANDS, heiko_ui_plugin::RunCommands::Off);
            let services = match self {
                Self::Agent(acting) => {
                    let access = host
                        .provided(Services::default())
                        .get::<Arc<dyn heiko_ui_plugin::agents::AgentsControl>>(
                        )
                        .and_then(|control| {
                            control.server_access(acting.profile.id)
                        })
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "Unknown agent {}",
                                acting.profile.id
                            )
                        })?;
                    services
                        .offer(names::ACTOR, acting.clone())
                        .offer(names::AGENT_SERVERS, access)
                }
                _ => services,
            };
            return Ok(Resources {
                dir,
                services,
                plugins: Vec::new(),
            });
        };
        let mut services = Services::default();
        let workspace = repo.repository().await?.run_workspace(name).await?;
        host.attach_keep_push_commit_hook(run.clone(), workspace.as_ref());
        let commands = match host.launcher_of(repo).await {
            Some(launcher) => {
                if let Some(repo_launcher) =
                    host.repo_launcher(repo, launcher.clone()).await
                {
                    services =
                        services.offer(names::REPO_LAUNCHER, repo_launcher);
                }
                heiko_ui_plugin::RunCommands::Through(launcher)
            }
            None => heiko_ui_plugin::RunCommands::Direct,
        };
        services = services
            .offer(names::TURN_HOOKS, workspace.turns())
            .offer(names::RUN_COMMANDS, commands);
        if let Some(source) = workspace.tree_source() {
            services = services.offer(names::REPO_TREE, source);
        }

        Ok(Resources {
            dir: workspace.dir(),
            services,
            plugins: workspace.agent_plugins(),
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
        let mut target = Target::Agent(
            Identity {
                id: owner,
                name: "review".to_owned().try_into().unwrap(),
                purpose: "Review changes".to_owned().try_into().unwrap(),
                servers: Default::default(),
            }
            .into(),
        );
        let expected = Actor {
            id: owner,
            via: Some(Hop::FIRST),
        };
        target.deliver(expected).unwrap();
        assert!(target.deliver(Actor::direct(AgentId::allocate())).is_err());
        let Target::Agent(acting) = target else {
            unreachable!()
        };
        assert_eq!(acting.actor(), expected);
    }
}
