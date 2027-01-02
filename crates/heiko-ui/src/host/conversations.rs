//! Conversations requested by host plugins. All starts go through
//! the same host driver so that every interface sees the new session.

use heiko_ui_plugin::{
    Conversations,
    Turn,
    Waking,
    agents::{
        Actor,
        AgentId,
        AgentsControl,
        NoticeId,
        github,
        work::{
            Checkout as Watched,
            CheckoutResult,
            CheckoutStatus,
            RepositoryAnswer,
            RepositoryRequest,
            RepositoryReview,
            StartChange,
        },
    },
    forge::RepositoryName,
    registry::HostFuture,
};
use tokio::sync::oneshot;

use super::*;

/// What a host half asked of the host, with where its answer goes.
pub(super) enum Ask {
    /// Open or resume a chat for a registered agent.
    Chat {
        origin: SessionOrigin,
        run: Option<String>,
        done: oneshot::Sender<anyhow::Result<RunId>>,
    },
    Turn {
        turn: Turn,
        done: oneshot::Sender<anyhow::Result<Waking>>,
    },
    Repositories {
        agent: AgentId,
        inbox: RunId,
        done: oneshot::Sender<anyhow::Result<github::Access>>,
    },
    RequestRepository {
        actor: Actor,
        inbox: RunId,
        repo: RepositoryName,
        done: oneshot::Sender<anyhow::Result<NoticeId>>,
    },
    ReviewRepository {
        review: RepositoryReview,
        done: oneshot::Sender<anyhow::Result<RepositoryAnswer>>,
    },
    GithubAccess {
        agent: AgentId,
        done: oneshot::Sender<anyhow::Result<Vec<RepositoryName>>>,
    },
    AgentWork {
        caller: ToolCaller,
        request: heiko_ui_plugin::agents::work::Operation,
    },
    Github {
        caller: github::Caller,
        read: github::Read,
        done: oneshot::Sender<anyhow::Result<serde_json::Value>>,
    },
    GithubOp {
        agent: AgentId,
        op: github::Operation,
        done: oneshot::Sender<anyhow::Result<github::OpOutput>>,
    },
    Start {
        opening: Opening,
        done: oneshot::Sender<anyhow::Result<RunId>>,
    },
    Steer {
        run: RunId,
        prompt: heiko_agent::agent::Prompt,
        done: oneshot::Sender<anyhow::Result<()>>,
    },
}

pub(super) struct Opening {
    pub(super) actor: Actor,
    pub(super) inbox: RunId,
    pub(super) change: StartChange,
}

pub(super) enum Opened {
    Existing(RunId),
    Started(Box<RunView>),
}

/// A live effect belongs to one waiting tool on one turn. A later turn
/// in the same session cannot revive the request.
pub(super) struct ToolCaller {
    pub(super) agent: AgentId,
    pub(super) run: RunId,
    turn: u64,
    pub(super) done: oneshot::Sender<anyhow::Result<serde_json::Value>>,
}

impl ToolCaller {
    fn active(runs: &RunTable, run: &RunId) -> Option<u64> {
        match &runs.get(run)?.turn {
            going::Turn::Active {
                id,
                control,
                phase: going::Phase::Running(_),
            } if !control.is_cancelled() => Some(*id),
            _ => None,
        }
    }

    pub(super) fn waiting(&self, host: &Host) -> bool {
        !self.done.is_closed()
            && Self::active(&host.run_table(), &self.run) == Some(self.turn)
    }
}

/// The forge of this host, which a plugin can offer later. The slots are
/// the host's: what fills them keeps the host's services, and this is in
/// one of those, so holding on to them would keep a closed host open.
#[derive(Clone)]
pub(super) struct ForgeSource {
    pub(super) fixed: Option<Arc<dyn heiko_ui_plugin::forge::Forge>>,
    pub(super) slots: std::sync::Weak<Mutex<heiko_ui_plugin::slots::Fills>>,
}

impl ForgeSource {
    pub(super) fn get(&self) -> Option<Arc<dyn heiko_ui_plugin::forge::Forge>> {
        self.fixed.clone().or_else(|| {
            let slots = self.slots.upgrade()?;
            let source = slots
                .lock()
                .expect("not poisoned")
                .get(&heiko_ui_plugin::forge::FORGE)?;
            source()
        })
    }
}

/// [`Conversations`] on this host.
pub(super) struct HostConversations {
    pub(super) store: Store,
    pub(super) run_table: Arc<Mutex<super::RunTable>>,
    pub(super) asks: mpsc::UnboundedSender<Ask>,
    pub(super) catalog_state: Arc<Mutex<super::repos::CatalogState>>,
    pub(super) forge: ForgeSource,
}

impl HostConversations {
    /// Sends what `ask` makes of `done` to the interface, and waits for
    /// its answer.
    fn ask<T: Send + 'static>(
        &self,
        ask: impl FnOnce(oneshot::Sender<anyhow::Result<T>>) -> Ask,
    ) -> HostFuture<'_, anyhow::Result<T>> {
        let (done, answer) = oneshot::channel();
        let sent = self.asks.send(ask(done));
        Box::pin(async move {
            sent.map_err(|_| anyhow::anyhow!("heiko is closing"))?;
            answer.await.map_err(|_| {
                anyhow::anyhow!("heiko's window closed before it answered")
            })?
        })
    }
}

impl HostConversations {
    fn open(
        &self,
        origin: SessionOrigin,
        run: Option<&str>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        let run = run.map(str::to_owned);
        let asked = self.ask(move |done| Ask::Chat { origin, run, done });
        Box::pin(async move { Ok(asked.await?.0.to_string()) })
    }
}

impl Conversations for HostConversations {
    fn checkout_status<'a>(
        &'a self,
        agent: AgentId,
        work: &'a Watched,
    ) -> HostFuture<'a, anyhow::Result<CheckoutStatus>> {
        Box::pin(async move {
            // An agent saves the watch before the checkout's first input.
            // A failed or interrupted start drops the issue admission guard.
            let opening = self
                .run_table
                .lock()
                .expect("not poisoned")
                .opening(agent.scope(), &work.issue);
            if opening || self.running(&work.run.0) {
                return Ok(CheckoutStatus::Running);
            }
            let receipt = super::issues::issue_request(agent, &work.issue);
            let Some(row) = self.store.launched(receipt).await? else {
                return Ok(CheckoutStatus::Absent);
            };
            // An abandoned attempt can have a newer successful retry.
            if row.id != work.run.0.as_ref() {
                return Ok(CheckoutStatus::Absent);
            }
            anyhow::ensure!(
                row.origin
                    .as_ref()
                    .and_then(
                        |origin| origin.delegated_checkout(agent, &work.issue)
                    )
                    .is_some_and(|(repo, _)| repo == &work.repository),
                "Checkout result belongs to a different owner or repository"
            );
            let result = match row.completion {
                None => return Ok(CheckoutStatus::Running),
                Some(Completion::Done { text }) => CheckoutResult::Completed {
                    summary: text.chars().take(1200).collect(),
                },
                Some(Completion::Failed { .. }) => CheckoutResult::Failed,
                Some(Completion::Cancelled { .. }) => CheckoutResult::Cancelled,
                Some(Completion::Interrupted {}) => CheckoutResult::Interrupted,
                Some(Completion::Limit { .. }) => CheckoutResult::Limit,
            };
            Ok(CheckoutStatus::Finished(result))
        })
    }

    fn running(&self, run: &str) -> bool {
        self.run_table
            .lock()
            .expect("not poisoned")
            .get(&RunId(run.into()))
            .is_some_and(|entry| entry.turn.control().is_some())
    }

    fn chat(
        &self,
        agent: heiko_ui_plugin::agents::AgentId,
        run: Option<&str>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        self.open(SessionOrigin::Inbox { agent }, run)
    }

    fn app_chat<'a>(
        &'a self,
        agent: AgentId,
        app: &'a heiko_ui_plugin::agents::apps::AppId,
        run: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        let app = app.clone();
        self.open(SessionOrigin::App { agent, app }, run)
    }

    fn ended<'a>(
        &'a self,
        agent: AgentId,
        run: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<heiko_ui_plugin::Ended>>> {
        Box::pin(async move {
            if self.running(run) {
                return Ok(None);
            }
            let row = self
                .store
                .run(run)
                .await?
                .ok_or_else(|| anyhow::anyhow!("No run {run}"))?;
            anyhow::ensure!(
                row.origin.as_ref().and_then(SessionOrigin::hears)
                    == Some(agent),
                "This session is not {agent}'s"
            );
            Ok(row.completion.map(|completion| heiko_ui_plugin::Ended {
                turns: row.turns,
                completion,
            }))
        })
    }

    fn received<'a>(
        &'a self,
        agent: heiko_ui_plugin::agents::AgentId,
        run: &'a str,
        request: heiko_ui_plugin::host::RequestId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            let Some(row) = self.store.run(run).await? else {
                return Ok(false);
            };
            HostRecord::for_run(&self.store, &row)
                .await?
                .received(agent, request)
        })
    }

    fn turn(&self, turn: Turn) -> HostFuture<'_, anyhow::Result<Waking>> {
        self.ask(move |done| Ask::Turn { turn, done })
    }

    fn agent_repositories(
        &self,
        agent: AgentId,
        inbox: RunId,
    ) -> HostFuture<'_, anyhow::Result<github::Access>> {
        self.ask(move |done| Ask::Repositories { agent, inbox, done })
    }

    fn agent_repositories_summary(
        &self,
        agent: AgentId,
    ) -> HostFuture<'_, anyhow::Result<github::Access>> {
        let access = {
            let catalog = self.catalog_state.lock().expect("not poisoned");
            repositories_of(&catalog, agent)
        };
        Box::pin(async move { Ok(access) })
    }

    fn connected(&self) -> HostFuture<'_, anyhow::Result<github::Connected>> {
        Box::pin(async move {
            let repositories = {
                let catalog = self.catalog_state.lock().expect("not poisoned");
                catalog.list.entries().len()
            };
            let github = match self.forge.get() {
                Some(forge) => forge.signed_in().await,
                None => None,
            };
            Ok(github::Connected {
                repositories,
                github,
            })
        })
    }

    fn request_repository(
        &self,
        actor: Actor,
        inbox: RunId,
        repo: RepositoryName,
    ) -> HostFuture<'_, anyhow::Result<NoticeId>> {
        self.ask(move |done| Ask::RequestRepository {
            actor,
            inbox,
            repo,
            done,
        })
    }

    fn review_repository(
        &self,
        review: RepositoryReview,
    ) -> HostFuture<'_, anyhow::Result<RepositoryAnswer>> {
        self.ask(move |done| Ask::ReviewRepository { review, done })
    }

    fn github_access(
        &self,
        agent: AgentId,
    ) -> HostFuture<'_, anyhow::Result<Vec<RepositoryName>>> {
        self.ask(move |done| Ask::GithubAccess { agent, done })
    }

    fn github(
        &self,
        caller: github::Caller,
        read: github::Read,
    ) -> HostFuture<'_, anyhow::Result<serde_json::Value>> {
        self.ask(move |done| Ask::Github { caller, read, done })
    }

    fn github_op(
        &self,
        agent: AgentId,
        op: github::Operation,
    ) -> HostFuture<'_, anyhow::Result<github::OpOutput>> {
        self.ask(move |done| Ask::GithubOp { agent, op, done })
    }

    fn agent_work(
        &self,
        agent: AgentId,
        run: RunId,
        request: heiko_ui_plugin::agents::work::Operation,
    ) -> HostFuture<'_, anyhow::Result<serde_json::Value>> {
        let Some(turn) = ToolCaller::active(
            &self.run_table.lock().expect("not poisoned"),
            &run,
        ) else {
            return Box::pin(async {
                anyhow::bail!("The issuing tool turn has ended")
            });
        };
        self.ask(move |done| Ask::AgentWork {
            caller: ToolCaller {
                agent,
                run,
                turn,
                done,
            },
            request,
        })
    }

    fn agent_change(
        &self,
        actor: heiko_ui_plugin::agents::Actor,
        inbox: RunId,
        change: StartChange,
    ) -> HostFuture<'_, anyhow::Result<RunId>> {
        self.ask(move |done| Ask::Start {
            opening: Opening {
                actor,
                inbox,
                change,
            },
            done,
        })
    }

    fn steer(
        &self,
        owner: OwnerId,
        run: RunId,
        prompt: heiko_agent::agent::Prompt,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            let session = HostRecord::load(&self.store, &run.0).await?;
            anyhow::ensure!(
                session.origin.owner() == owner,
                "This session belongs to another owner"
            );
            self.ask(move |done| Ask::Steer { run, prompt, done }).await
        })
    }
}

impl Host {
    /// A run under the same identity may be working in a checkout or be
    /// an independent direct chat. Only the registered Inbox can dispatch.
    pub(super) async fn inbox_control(
        &self,
        agent: AgentId,
        run: &RunId,
    ) -> anyhow::Result<Arc<dyn AgentsControl>> {
        let control = self.agent_control()?;
        anyhow::ensure!(
            self.is_running(run)
                && control.inbox(agent).await?.as_ref() == Some(run)
                && HostRecord::load(&self.store, &run.0).await?.origin.inbox()
                    == Some(agent),
            "Use this tool from the agent's Inbox"
        );
        Ok(control)
    }

    pub(super) async fn request_repository(
        &self,
        actor: Actor,
        inbox: &RunId,
        repo: RepositoryName,
    ) -> anyhow::Result<NoticeId> {
        let control = self.inbox_control(actor.id, inbox).await?;
        let listing = self
            .catalog_state()
            .list
            .checkout_listing(&repo, actor.id)?;
        control
            .request_repository(
                actor.id,
                RepositoryRequest {
                    repo,
                    listing,
                    via: actor.via,
                },
            )
            .await
    }

    pub(super) async fn agent_repositories(
        &self,
        agent: AgentId,
        inbox: &RunId,
    ) -> anyhow::Result<github::Access> {
        self.inbox_control(agent, inbox).await?;
        Ok(repositories_of(&self.catalog_state(), agent))
    }
}

/// What `agent` may use. An app can show it on its page, so it comes from
/// the catalog itself: the driver draws the pages before it answers anyone.
fn repositories_of(
    catalog: &super::repos::CatalogState,
    agent: AgentId,
) -> github::Access {
    github::Access {
        repositories: catalog
            .list
            .entries()
            .iter()
            .filter_map(|repo| repo.for_agent(agent))
            .collect(),
        github: catalog.list.github_reads.repos(agent).cloned().collect(),
        github_grants: catalog
            .list
            .github_reads
            .all_remotes(agent)
            .map(|(repo, grants)| github::RepoAccess {
                repo: repo.clone(),
                read: grants.read.is_some(),
                issues_write: grants.issues_write.is_some(),
                actions_write: grants.actions_write.is_some(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// An app on show reads what is connected and what each agent may use.
    /// The driver draws it before it answers anyone, so waiting for the
    /// driver here kept heiko from starting.
    #[test]
    fn what_an_app_shows_does_not_wait_for_the_driver() {
        heiko_testing::block_on_io(async {
            // The driver holds its end and never answers.
            let (asks, _driver) = mpsc::unbounded_channel();
            let conversations = HostConversations {
                store: heiko_store_sqlite::memory().await.unwrap(),
                run_table: Arc::default(),
                asks,
                catalog_state: Arc::default(),
                forge: ForgeSource {
                    fixed: None,
                    slots: std::sync::Weak::new(),
                },
            };
            let soon = Duration::from_secs(5);
            let connected =
                tokio::time::timeout(soon, conversations.connected())
                    .await
                    .expect("answers by itself")
                    .unwrap();
            assert_eq!((connected.repositories, connected.github), (0, None));
            let access = tokio::time::timeout(
                soon,
                conversations.agent_repositories_summary(AgentId::allocate()),
            )
            .await
            .expect("answers by itself")
            .unwrap();
            assert!(access.repositories.is_empty());
        });
    }
}
