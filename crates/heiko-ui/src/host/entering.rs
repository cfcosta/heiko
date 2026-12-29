//! Resolve the resources granted to one session.

use std::path::PathBuf;

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::agents::{Identity, SessionOwner};

use super::*;

/// Who owns the session is independent of where its files live.
pub(super) struct Target {
    pub(super) owner: SessionOwner,
    work: Work,
}

enum Work {
    Direct(Option<Listed>),
    Inbox(Option<heiko_ui_plugin::host::RequestId>),
}

/// Reserve the run identity before granting work. A failed admission opens
/// neither a workspace nor a session in the store.
pub(super) struct Reserved {
    pub(super) target: Target,
    pub(super) session: NewSession,
    pub(super) assignment: Option<super::issues::OpeningIssue>,
}

impl Target {
    pub(super) fn reserve(
        self,
        assignment: Option<super::issues::OpeningIssue>,
    ) -> Reserved {
        Reserved {
            session: NewSession::owned(self.origin()),
            target: self,
            assignment,
        }
    }
}

pub(super) struct Built {
    pub(super) tracking: super::issues::Tracking,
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
        view.owner = self.run.owner.id();
        view.checkout = self.run.checkout.map(|repo| repo.id);
        view.issue = self.issue.map(Into::into);
        view.push_input(prompt.source(), prompt.text.clone());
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
            owner: SessionOwner::Personal,
            work: Work::Direct(checkout),
        }
    }

    pub(super) fn agent(
        profile: Identity,
        checkout: Option<Listed>,
        via: Option<heiko_ui_plugin::agents::Hop>,
    ) -> Self {
        Self {
            owner: SessionOwner::work(profile, via),
            work: Work::Direct(checkout),
        }
    }

    pub(super) fn origin(&self) -> SessionOrigin {
        SessionOrigin {
            owner: self.owner.id(),
            checkout: self.checkout().map(|slot| slot.id.clone()),
        }
    }

    pub(super) fn inbox(
        profile: Identity,
        via: Option<heiko_ui_plugin::agents::Hop>,
        request: Option<heiko_ui_plugin::host::RequestId>,
    ) -> Self {
        Self {
            owner: SessionOwner::Agent {
                session: heiko_ui_plugin::agents::AgentSession::Inbox(
                    heiko_ui_plugin::agents::Actor {
                        id: profile.id,
                        via,
                    },
                ),
                name: profile.name,
                purpose: profile.purpose,
            },
            work: Work::Inbox(request),
        }
    }

    pub(super) fn checkout(&self) -> Option<&Listed> {
        match &self.work {
            Work::Direct(repo) => repo.as_ref(),
            Work::Inbox(_) => None,
        }
    }

    pub(super) fn activation(
        &self,
        plan: SessionPlan,
    ) -> heiko_ui_plugin::HostEntry {
        use heiko_ui_plugin::HostEntry;
        let via = self.owner.actor().and_then(|actor| actor.via);
        if let Work::Inbox(Some(request)) = self.work {
            HostEntry::Delivered { request, plan, via }
        } else if let Some(via) = via {
            HostEntry::Peer { plan, via }
        } else {
            HostEntry::Activated(plan)
        }
    }

    fn services(&self, host: &Host) -> anyhow::Result<Services> {
        let services = Services::default();
        let Some(actor) = self.owner.actor() else {
            return Ok(services);
        };
        let id = actor.id;
        let access = host
            .agent_control()?
            .server_access(id)
            .ok_or_else(|| anyhow::anyhow!("Unknown agent {id}"))?;
        Ok(services.offer(names::AGENT_SERVERS, access))
    }

    pub(super) async fn open(
        &self,
        host: &Host,
        run: &RunId,
    ) -> anyhow::Result<Resources> {
        use heiko_ui_plugin::RunCommands;
        let mut services = self.services(host)?;
        let name = run.storage_key();
        let Some(repo) = self.checkout() else {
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
        if let SessionOwner::Personal = self.owner {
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
