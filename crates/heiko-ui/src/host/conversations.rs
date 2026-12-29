//! Conversations requested by host plugins. All starts go through
//! the same host driver so that every interface sees the new session.

use heiko_ui_plugin::{Conversations, Turn, Waking, registry::HostFuture};
use tokio::sync::oneshot;

use super::*;

/// What a host half asked of the host, with where its answer goes.
pub(super) enum Ask {
    /// Open or resume a chat for a registered agent.
    Chat {
        agent: heiko_ui_plugin::agents::AgentId,
        run: Option<String>,
        done: oneshot::Sender<anyhow::Result<RunId>>,
    },
    Turn {
        turn: Turn,
        done: oneshot::Sender<anyhow::Result<Waking>>,
    },
    Wake {
        run: RunId,
        text: String,
        done: oneshot::Sender<anyhow::Result<Waking>>,
    },
    /// A new conversation in the requesting plugin’s scope.
    Start {
        owner: OwnerId,
        text: String,
        issue: Option<IssueId>,
        done: oneshot::Sender<anyhow::Result<RunId>>,
    },
    Steer {
        owner: OwnerId,
        run: RunId,
        prompt: heiko_agent::agent::Prompt,
        done: oneshot::Sender<anyhow::Result<()>>,
    },
}

/// [`Conversations`] on this host.
pub(super) struct HostConversations {
    pub(super) store: Store,
    pub(super) run_table: Arc<Mutex<super::RunTable>>,
    pub(super) asks: mpsc::UnboundedSender<Ask>,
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

impl Conversations for HostConversations {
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
        let run = run.map(str::to_owned);
        let asked = self.ask(move |done| Ask::Chat { agent, run, done });
        Box::pin(async move { Ok(asked.await?.0.to_string()) })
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

    /// A chat with a turn going is busy here; the interface starts the
    /// others, as it does an agent's turns.
    fn wake(
        &self,
        run: &str,
        text: String,
    ) -> HostFuture<'_, anyhow::Result<Waking>> {
        let run = RunId(run.into());
        if self
            .run_table
            .lock()
            .expect("not poisoned")
            .get(&run)
            .is_some_and(|entry| entry.turn.control().is_some())
        {
            return Box::pin(async { Ok(Waking::Busy) });
        }
        let (done, answer) = oneshot::channel();
        let sent = self.asks.send(Ask::Wake { run, text, done });
        Box::pin(async move {
            sent.map_err(|_| anyhow::anyhow!("heiko is closing"))?;
            answer.await.map_err(|_| {
                anyhow::anyhow!("heiko's window closed before it answered")
            })?
        })
    }

    fn start(
        &self,
        owner: OwnerId,
        text: String,
        issue: Option<IssueId>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        let started = self.ask(move |done| Ask::Start {
            owner,
            text,
            issue,
            done,
        });
        Box::pin(async move { Ok(started.await?.0.to_string()) })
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
                session.origin.owner == owner,
                "This session belongs to another owner"
            );
            self.ask(move |done| Ask::Steer {
                owner: session.origin.owner,
                run,
                prompt,
                done,
            })
            .await
        })
    }
}
