//! Resolve the resources granted to one session.

use std::path::PathBuf;

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::agents::{
    Actor,
    AgentSession,
    Hop,
    Identity,
    SessionOwner,
    work::{Assignment, Checkout, Delegation, RepositoryGrantId},
};

use super::*;

/// Only a change can open an agent checkout. An Inbox always runs in its
/// own directory, and a personal request cannot supply an agent identity.
pub(super) enum Target {
    Personal(Option<Listed>),
    Inbox {
        profile: Identity,
        via: Option<Hop>,
        request: Option<heiko_ui_plugin::host::RequestId>,
    },
    Change {
        profile: Identity,
        via: Option<Hop>,
        repo: Listed,
        admission: Admission,
    },
}

pub(super) enum Admission {
    Starting {
        inbox: RunId,
        grant: RepositoryGrantId,
    },
    Resuming,
}

/// Reserve the run identity before granting work. A failed admission opens
/// neither a workspace nor a session in the store.
pub(super) struct Reserved<I> {
    target: Target,
    session: NewSession,
    assignment: I,
}

impl Reserved<Option<issues::OpeningIssue>> {
    pub(super) fn personal(
        repo: Option<Listed>,
        assignment: Option<super::issues::OpeningIssue>,
    ) -> Self {
        let checkout = repo.as_ref().map(|listed| listed.id.clone());
        Self {
            session: NewSession::owned(SessionOrigin::Personal { checkout }),
            target: Target::Personal(repo),
            assignment,
        }
    }
}

impl Reserved<issues::OpeningIssue> {
    pub(super) fn from_inbox(
        host: &Host,
        profile: Identity,
        via: Option<Hop>,
        inbox: RunId,
        repository: RepoId,
        ready: issues::ReadyIssue,
    ) -> anyhow::Result<(Self, Assignment)> {
        let assignment = ready.into_opening();
        let issue = assignment.snapshot.id.clone();
        let (target, origin) = Target::from_inbox(
            host,
            profile,
            via,
            inbox.clone(),
            &repository,
            issue.clone(),
        )?;
        let session = NewSession::owned(origin);
        let work = Assignment {
            checkout: Checkout {
                via,
                run: session.id().clone(),
                issue,
                repository,
            },
            inbox,
            brief: assignment.snapshot.brief.clone(),
        };
        Ok((
            Self {
                session,
                target,
                assignment,
            },
            work,
        ))
    }
}

impl Host {
    pub(super) async fn start_session(
        &self,
        prompt: Prompt,
        choice: &ModelChoice,
        opening: Reserved<impl Into<Option<issues::OpeningIssue>>>,
    ) -> anyhow::Result<RunView> {
        let Reserved {
            target,
            session,
            assignment,
        } = opening;
        let assignment = assignment.into();
        let issue = assignment.as_ref().map(|claim| claim.snapshot.id.clone());
        uploads::keep_uploads(&self.uploads_dir(), &prompt.images).await;
        let choice = &self.models().fit(choice.clone());
        let built = self
            .agent_for_run(choice, &target, session.id(), issue)
            .await?;
        let running = target.admitted(self, || {
            session.start(&built.agent, prompt.clone(), &self.store)
        })?;
        {
            let mut rt = self.run_table();
            rt.entry(&running.id()).unshown = Some(Vec::new());
            self.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        }
        let (id, started) = self.track(running, &built, choice, None);
        if let Err(error) = started.stored().await {
            self.take_unshown(&id);
            return Err(error);
        }
        if let Err(error) = built.tracking.notify(&id).await {
            // The input is durable. The first turn or its replay can repair the projection.
            eprintln!(
                "{}'s tracker could not record its assignment: {error}",
                id.0
            );
        }
        let mut view = built.view(id, &prompt);
        if let Some(issue) = assignment {
            view.title = issue.title();
            if let Err(error) =
                self.store.set_title(&view.id.0, &view.title).await
            {
                eprintln!("Cannot save issue title for {}: {error}", view.id.0);
            }
        }
        Ok(view)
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
            crate::titles::from_text(&prompt.text),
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
    fn principal(&self) -> Option<(&Identity, AgentSession)> {
        let actor = |profile: &Identity, via| Actor {
            id: profile.id,
            via,
        };
        match self {
            Self::Personal(_) => None,
            Self::Inbox { profile, via, .. } => {
                Some((profile, AgentSession::Inbox(actor(profile, *via))))
            }
            Self::Change {
                profile,
                via,
                admission,
                ..
            } => {
                let actor = actor(profile, *via);
                let session = match admission {
                    Admission::Starting { .. } => AgentSession::Assigned(actor),
                    Admission::Resuming => AgentSession::Work(actor),
                };
                Some((profile, session))
            }
        }
    }

    pub(super) fn owner(&self) -> SessionOwner {
        let Some((profile, session)) = self.principal() else {
            return SessionOwner::Personal;
        };
        SessionOwner::Agent {
            session,
            name: profile.name.clone(),
            purpose: profile.purpose.clone(),
        }
    }

    fn actor(&self) -> Option<Actor> {
        self.principal().map(|(_, session)| session.actor())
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
            delegation: Delegation { issue, grant },
        };
        Ok((
            Self::Change {
                profile,
                via,
                repo,
                admission: Admission::Starting { inbox, grant },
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
        let Self::Change {
            profile,
            repo,
            admission: Admission::Starting { inbox, grant },
            ..
        } = self
        else {
            return Ok(begin());
        };
        anyhow::ensure!(
            host.is_running(inbox),
            "The issuing Inbox is no longer active"
        );
        let catalog = host.catalog_state();
        let current = catalog
            .list
            .repo_by_id(&repo.id)
            .and_then(|listed| listed.checkout_grant(profile.id));
        anyhow::ensure!(
            current == Some(*grant),
            "Repository access changed before work could start"
        );
        Ok(begin())
    }

    pub(super) fn delivery(
        &self,
    ) -> Option<(Actor, heiko_ui_plugin::host::RequestId)> {
        let Self::Inbox {
            request: Some(request),
            ..
        } = self
        else {
            return None;
        };
        Some((self.actor()?, *request))
    }

    pub(super) fn checkout(&self) -> Option<&Listed> {
        match self {
            Self::Personal(repo) => repo.as_ref(),
            Self::Change { repo, .. } => Some(repo),
            Self::Inbox { .. } => None,
        }
    }

    pub(super) fn activation(
        &self,
        plan: SessionPlan,
    ) -> heiko_ui_plugin::HostEntry {
        use heiko_ui_plugin::HostEntry;
        let via = self.actor().and_then(|actor| actor.via);
        match self.delivery() {
            Some((_, request)) => HostEntry::Delivered { request, plan, via },
            _ => match via {
                Some(via) => HostEntry::Peer { plan, via },
                None => HostEntry::Activated(plan),
            },
        }
    }

    fn services(&self, host: &Host) -> anyhow::Result<Services> {
        let services = Services::default();
        let Some(actor) = self.actor() else {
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
        let revisions = host.revisions.clone();
        let id = run.clone();
        workspace.turns.on_commit(move |_| revisions.changed(&id));
        if let Self::Personal(_) = self {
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
            let direct =
                Target::Personal(Some(host.checkout_by_id(&repo.id).unwrap()));
            direct.admitted(&host, || ()).unwrap();
        });
    }
}
