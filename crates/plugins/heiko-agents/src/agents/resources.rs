//! The MCP resources agents watch (ADR 0037): one task per `mcp`
//! trigger a live version declares, which watches its resource through
//! the host's servers, reads it when it changes, and queues an event
//! when what it reads differs from what it read last. A watch ends with
//! its connection; the task then watches again, reading once, so a
//! change missed in between still fires. What it keeps is
//! `crate::resource`'s.

use heiko_ai::retry::{RetryPolicy, jitter};
use heiko_ui_plugin::{WatchError, agents::ServerAccess};

use super::*;
use crate::{Resource, resource};

impl Agents {
    /// The same agents, their watches waiting from `first` to `longest`
    /// to start again. Before it is shared.
    pub fn with_watch_waits(
        mut self,
        first: Duration,
        longest: Duration,
    ) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("set before the agents are shared")
            .resources
            .waits = (first, longest);
        self
    }

    /// Stops every watch, as heiko does when it goes.
    pub async fn close_watches(&self) {
        self.0.resources.close();
    }

    pub(super) async fn run_watch(
        self,
        source: Watch<Resource>,
        status: watchers::Status,
    ) {
        let (agent, trigger, kind) = (source.agent, &source.name, &source.kind);
        let Some(access) = self.server_access(agent) else {
            return;
        };
        let (first, longest) = self.0.resources.waits;
        let mut failures = 0;
        loop {
            let watched = self
                .watch_once(&access, &source, &status, &mut failures)
                .await;
            status.set(false);
            // A server that cannot subscribe will not soon learn to: it
            // tries again when its connection changes, or after the
            // longest wait.
            let mut wait = None;
            let mut unsupported = false;
            if let Err(error) = watched {
                failures += 1;
                if matches!(error, WatchError::Unsupported(_)) {
                    wait = Some(longest);
                    unsupported = true;
                }
                eprintln!("{NAME}: {agent}'s watch {trigger}: {error}");
                self.0
                    .store
                    .update(agent, |kept| {
                        if let Some(watched) =
                            source.cursor(kept, |k| &mut k.cursors.resources)
                        {
                            watched.error = Some(error.to_string());
                        }
                    })
                    .await
                    .unwrap_or_else(|e| eprintln!("{NAME}: {agent}: {e:#}"));
            }
            self.0.env.refresh();
            let wait = wait.unwrap_or_else(|| {
                RetryPolicy {
                    max_attempts: u32::MAX,
                    base: first,
                    max_delay: longest,
                }
                .delay(failures.max(1), jitter())
            });
            let changed = async {
                if unsupported {
                    self.0.env.server_changed(&access, &kind.server).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = changed => {}
            }
        }
    }

    /// Watches `agent`'s resource `trigger` once, until the watch ends:
    /// reads it as the watch starts, then each time it changes. Once it
    /// watches, `failures` starts over.
    async fn watch_once(
        &self,
        access: &ServerAccess,
        source: &Watch<Resource>,
        status: &watchers::Status,
        failures: &mut u32,
    ) -> Result<(), WatchError> {
        let (agent, kind) = (source.agent, &source.kind);
        let mut watch = self
            .0
            .env
            .watch_resource(access, &kind.server, &kind.uri)
            .await?;
        *failures = 0;
        status.set(true);
        self.0
            .store
            .update(agent, |kept| {
                if let Some(watched) =
                    source.cursor(kept, |k| &mut k.cursors.resources)
                {
                    watched.error = None;
                }
            })
            .await
            .map_err(|e| WatchError::Failed(format!("{e:#}")))?;
        self.0.env.refresh();
        // What changed while it did not watch fires now.
        self.read_watched(access, source).await?;
        while watch.changed().await {
            self.read_watched(access, source).await?;
        }
        Ok(())
    }

    /// Reads `agent`'s watched resource and keeps its digest; queues an
    /// event when it differs from the last read, but not on the first.
    /// A read that fails says why on the agent's page; the watch goes
    /// on.
    async fn read_watched(
        &self,
        access: &ServerAccess,
        source: &Watch<Resource>,
    ) -> Result<(), WatchError> {
        let (agent, kind) = (source.agent, &source.kind);
        let read = self
            .0
            .env
            .read_resource(access, &kind.server, &kind.uri)
            .await;
        let now = self.0.clock.now();
        self.0
            .store
            .update(agent, |kept| {
                let Some(watched) =
                    source.cursor(kept, |k| &mut k.cursors.resources)
                else {
                    return;
                };
                let trigger = &source.name;
                let read = match read {
                    Ok(read) => read,
                    Err(error) => {
                        eprintln!("{NAME}: {agent}'s watch {trigger}: {error}");
                        watched.error = Some(error);
                        return;
                    }
                };
                watched.error = None;
                let data = resource::contents(&read);
                let digest = resource::digest(&data);
                let before = watched.digest.replace(digest.clone());
                if before.is_none()
                    || before.as_deref() == Some(digest.as_str())
                {
                    return;
                }
                let id = resource::event_id(&kind.uri, &digest);
                kept.enqueue(Event {
                    trigger: trigger.to_owned(),
                    kind: Kind::Mcp,
                    id,
                    at: now,
                    data,
                });
            })
            .await
            .map_err(|e| WatchError::Failed(format!("{e:#}")))?;
        self.0.env.refresh();
        Ok(())
    }
}
