//! Resolve the resources granted to one session.

use std::path::PathBuf;

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::agents::{
    Hop,
    Identity,
    SessionOwner,
    work::{Delegation, RepositoryGrantId},
};

use super::*;

/// Who owns the session is independent of where its files live.
pub(super) struct Target {
    pub(super) owner: SessionOwner,
    work: Work,
}

enum Work {
    Direct(Option<Listed>),
    FromInbox {
        inbox: RunId,
        repo: Listed,
        grant: RepositoryGrantId,
    },
    Inbox(Option<heiko_ui_plugin::host::RequestId>),
}

/// Reserve the run identity before granting work. A failed admission opens
/// neither a workspace nor a session in the store.
pub(super) struct Reserved {
    pub(super) target: Target,
    pub(super) session: NewSession,
    pub(super) assignment: Option<super::issues::OpeningIssue>,
}

impl Reserved {
    pub(super) fn from_inbox(
        host: &Host,
        profile: Identity,
        via: Option<Hop>,
        inbox: RunId,
        repository: &RepoId,
        assignment: super::issues::OpeningIssue,
    ) -> anyhow::Result<Self> {
        let (target, origin) = Target::from_inbox(
            host,
            profile,
            via,
            inbox,
            repository,
            assignment.id.clone(),
        )?;
        Ok(Self {
            session: NewSession::owned(origin),
            target,
            assignment: Some(assignment),
        })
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
    pub(super) fn direct(
        host: &Host,
        owner: OwnerId,
        checkout: Option<Listed>,
        via: Option<Hop>,
    ) -> anyhow::Result<Self> {
        let owner = match owner {
            OwnerId::Personal => SessionOwner::Personal,
            OwnerId::Agent(id) => SessionOwner::work(host.identity(id)?, via),
        };
        Ok(Self {
            owner,
            work: Work::Direct(checkout),
        })
    }

    /// Only an autonomous launch depends on the issuing Inbox and grant.
    /// Later turns keep the assignment. Publication rechecks the original grant.
    fn from_inbox(
        host: &Host,
        profile: Identity,
        via: Option<Hop>,
        inbox: RunId,
        repository: &RepoId,
        issue: IssueId,
    ) -> anyhow::Result<(Self, SessionOrigin)> {
        let (repo, grant) = host
            .catalog_state()
            .list
            .manageable(repository)
            .and_then(|repo| {
                repo.checkout_grant(profile.id)
                    .map(|grant| (repo.clone(), grant))
            })
            .ok_or_else(|| {
                anyhow::anyhow!("Choose a repository granted in Agent settings")
            })?;
        let origin = SessionOrigin::Checkout {
            agent: profile.id,
            checkout: repo.id.clone(),
            delegation: Some(Delegation { issue, grant }),
        };
        Ok((
            Self {
                owner: SessionOwner::work(profile, via),
                work: Work::FromInbox { inbox, repo, grant },
            },
            origin,
        ))
    }

    /// Keep the final grant check and synchronous launch together. No
    /// catalog lock is held while the workspace and model are prepared.
    pub(super) fn admitted<T>(
        &self,
        host: &Host,
        begin: impl FnOnce() -> T,
    ) -> anyhow::Result<T> {
        let Work::FromInbox { inbox, repo, grant } = &self.work else {
            return Ok(begin());
        };
        anyhow::ensure!(
            host.is_running(inbox),
            "The issuing Inbox is no longer active"
        );
        let catalog = host.catalog_state();
        let current = self.owner.actor().and_then(|actor| {
            catalog.list.repo_by_id(&repo.id)?.checkout_grant(actor.id)
        });
        anyhow::ensure!(
            current == Some(*grant),
            "Repository access changed before work could start"
        );
        Ok(begin())
    }

    pub(super) fn delegated(&self) -> bool {
        matches!(self.work, Work::FromInbox { .. })
    }

    pub(super) fn inbox(
        profile: Identity,
        via: Option<Hop>,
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

    pub(super) fn delivery(&self) -> Option<heiko_ui_plugin::host::RequestId> {
        match self.work {
            Work::Inbox(request) => request,
            _ => None,
        }
    }

    pub(super) fn checkout(&self) -> Option<&Listed> {
        match &self.work {
            Work::Direct(repo) => repo.as_ref(),
            Work::FromInbox { repo, .. } => Some(repo),
            Work::Inbox(_) => None,
        }
    }

    pub(super) fn activation(
        &self,
        plan: SessionPlan,
    ) -> heiko_ui_plugin::HostEntry {
        use heiko_ui_plugin::HostEntry;
        let via = self.owner.actor().and_then(|actor| actor.via);
        match self.delivery() {
            Some(request) => HostEntry::Delivered { request, plan, via },
            _ => match via {
                Some(via) => HostEntry::Peer { plan, via },
                None => HostEntry::Activated(plan),
            },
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
        self.admitted(host, || ())?;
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

#[cfg(test)]
mod tests {
    use heiko_testing::scripted::ScriptedModel;
    use heiko_ui_plugin::agents::{AgentId, work::RepositoryPermission};

    use super::*;

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "test driving an in-memory host (ADR 0028)"
    )]
    fn a_reserved_checkout_cannot_start_under_a_replacement_grant() {
        let (dir, host) = crate::test_support::test_host();
        let repo = host
            .catalog_state()
            .list
            .register(&dir.path().join("checkout"), RepoSource::Existing)
            .unwrap();
        let profile = Identity {
            id: AgentId::allocate(),
            name: "milo".to_owned().try_into().unwrap(),
            purpose: "Review changes".to_owned().try_into().unwrap(),
            servers: Default::default(),
        };
        let grant = |allow| {
            let mut catalog = host.catalog_state();
            let view = catalog.list.repo_by_id(&repo.id).unwrap().describe();
            let grant = view.agent_access.unwrap().change(
                &repo.id,
                profile.id,
                RepositoryPermission::Checkout,
                allow,
            );
            catalog.list.grant(&grant).unwrap();
        };
        host.block_on(async {
            let model = Agent::new(ScriptedModel::new().turn(|t| t.text("ok")));
            let turn = model.start("first", &host.store);
            let inbox = turn.id();
            host.run_table().entry(&inbox).turn.start(7, turn.control());
            let request = || {
                Target::from_inbox(
                    &host,
                    profile.clone(),
                    None,
                    inbox.clone(),
                    &repo.id,
                    "issue".to_owned().try_into().unwrap(),
                )
            };
            assert!(request().is_err());
            grant(true);
            let (reserved, origin) = request().unwrap();
            assert_eq!(
                origin.delegation().unwrap().grant,
                host.checkout_by_id(&repo.id)
                    .unwrap()
                    .checkout_grant(profile.id)
                    .unwrap()
            );
            reserved.admitted(&host, || ()).unwrap();
            grant(false);
            grant(true);
            assert!(
                reserved.admitted(&host, || panic!("stale launch")).is_err()
            );

            let (fresh, _) = request().unwrap();
            fresh.admitted(&host, || ()).unwrap();
            host.run_table().entry(&inbox).turn.finish(7);
            assert!(
                fresh.admitted(&host, || panic!("inactive Inbox")).is_err()
            );

            grant(false);
            let direct = Target {
                owner: SessionOwner::work(profile.clone(), None),
                work: Work::Direct(Some(
                    host.checkout_by_id(&repo.id).unwrap(),
                )),
            };
            direct.admitted(&host, || ()).unwrap();
        });
    }
}
