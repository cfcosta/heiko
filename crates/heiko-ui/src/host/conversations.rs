//! What a plugin's host half drives of this host's conversations (ADR
//! 0037): an agent's repository, made and listed, turns of the chat it
//! talks in that the agent's events start, and any chat a plugin wakes
//! later (ADR 0039).
//!
//! Whether a chat is going is read here. Making an agent and starting a
//! turn go to the interface, which shows the turn as it starts, then
//! has the host start it ([`Host::attach`] answers them).

use heiko_ui_plugin::{Conversations, Turn, Waking, registry::HostFuture};
use tokio::sync::oneshot;

use super::*;

/// What a host half asked of the host, with where its answer goes.
pub(super) enum Ask {
    MakeRepo {
        kind: String,
        name: String,
        done: oneshot::Sender<anyhow::Result<heiko_ui_plugin::CreatedRepo>>,
    },
    ChatIn {
        repo: RepoId,
        done: oneshot::Sender<anyhow::Result<RunId>>,
    },
    /// The chat `run` while it takes messages, else a new one in
    /// `repo`'s project; its id answers.
    Chat {
        repo: String,
        run: Option<String>,
        done: oneshot::Sender<anyhow::Result<RunId>>,
    },
    Turn {
        turn: Turn,
        done: oneshot::Sender<anyhow::Result<()>>,
    },
    Wake {
        run: RunId,
        text: String,
        done: oneshot::Sender<anyhow::Result<Waking>>,
    },
    /// A chat started in `repo` on the person's `text`, on the issue
    /// `issue` or a new one; its id answers.
    Start {
        repo: String,
        text: String,
        issue: Option<String>,
        done: oneshot::Sender<anyhow::Result<RunId>>,
    },
    /// The person's `text` said to `run`.
    Steer {
        run: RunId,
        text: String,
        done: oneshot::Sender<anyhow::Result<()>>,
    },
}

/// [`Conversations`] on this host.
pub(super) struct HostConversations {
    pub(super) run_table: Arc<Mutex<super::RunTable>>,
    pub(super) catalog_state: Arc<Mutex<super::repos::CatalogState>>,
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
    fn make_repo(
        &self,
        kind: &str,
        name: &str,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        let created = self.make_repo_with_identity(kind, name);
        Box::pin(async move { created.await.map(|_| ()) })
    }

    fn make_repo_with_identity(
        &self,
        kind: &str,
        name: &str,
    ) -> HostFuture<'_, anyhow::Result<heiko_ui_plugin::CreatedRepo>> {
        let (kind, name) = (kind.to_owned(), name.to_owned());
        self.ask(move |done| Ask::MakeRepo { kind, name, done })
    }

    fn chat_in(&self, repo: &RepoId) -> HostFuture<'_, anyhow::Result<String>> {
        let repo = repo.clone();
        let asked = self.ask(move |done| Ask::ChatIn { repo, done });
        Box::pin(async move { Ok(asked.await?.0.to_string()) })
    }

    fn project_of(&self, repo: &str) -> Option<heiko_ui_plugin::ProjectId> {
        self.catalog_state
            .lock()
            .expect("not poisoned")
            .list
            .project_of_named(repo)
            .map(|project| project.id.clone())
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
        repo: &str,
        run: Option<&str>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        let (repo, run) = (repo.to_owned(), run.map(str::to_owned));
        let asked = self.ask(move |done| Ask::Chat { repo, run, done });
        Box::pin(async move { Ok(asked.await?.0.to_string()) })
    }

    fn turn(&self, turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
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
        repo: &str,
        text: String,
        issue: Option<String>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        let repo = repo.to_owned();
        let started = self.ask(move |done| Ask::Start {
            repo,
            text,
            issue,
            done,
        });
        Box::pin(async move { Ok(started.await?.0.to_string()) })
    }

    fn steer(
        &self,
        run: &str,
        text: String,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        let run = RunId(run.into());
        self.ask(move |done| Ask::Steer { run, text, done })
    }
}
