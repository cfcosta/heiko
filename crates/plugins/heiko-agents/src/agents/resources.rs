//! The MCP resources agents watch (ADR 0037): one task per `mcp`
//! trigger a live version declares, which watches its resource through
//! the host's servers, reads it when it changes, and queues an event
//! when what it reads differs from what it read last. A watch ends with
//! its connection; the task then watches again, reading once, so a
//! change missed in between still fires. What it keeps is
//! `crate::resource`'s.

use std::path::Path;

use heiko_ui_plugin::WatchError;

use super::*;
use crate::{
    resource::{self, Watched},
    stream,
};

/// The `mcp` triggers `read`'s live version declares, by trigger.
pub(super) fn declared(read: &Read) -> Vec<(String, TriggerKind)> {
    watchers::declared(read, |k| matches!(k, TriggerKind::Mcp { .. }))
}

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

    /// Keeps a watch on each resource `declared` names, by agent, and
    /// only those: one removed or changed stops, one new starts.
    /// Whether anything changed.
    pub(super) async fn keep_watches(
        &self,
        declared: Vec<(String, Vec<(String, TriggerKind)>)>,
    ) -> bool {
        self.keep_triggers(
            &self.0.resources,
            declared,
            |kept| &mut kept.resources,
            |w| &w.kind,
            Watched::new,
            |agents, agent, trigger, kind, cancel| async move {
                agents.run_watch(&agent, &trigger, &kind, &cancel).await;
            },
        )
        .await
    }

    /// Watches `agent`'s resource `trigger` until `cancel`: watches it,
    /// and watches again when the watch ends.
    async fn run_watch(
        &self,
        agent: &str,
        trigger: &str,
        kind: &TriggerKind,
        cancel: &CancellationToken,
    ) {
        let TriggerKind::Mcp { server, uri } = kind else {
            return;
        };
        let key = (agent.to_owned(), trigger.to_owned());
        let (first, longest) = self.0.resources.waits;
        let mut failures = 0;
        loop {
            let watched = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                watched = self.watch_once(agent, trigger, kind, server, uri, &mut failures) => watched,
            };
            self.0.resources.mark_closed(&key);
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
                        if let Some(watched) = kept.resources.get_mut(trigger)
                            && watched.kind == *kind
                        {
                            watched.error = Some(error.to_string());
                        }
                    })
                    .await
                    .unwrap_or_else(|e| eprintln!("{NAME}: {agent}: {e:#}"));
            }
            self.0.env.refresh();
            let wait = wait.unwrap_or_else(|| {
                stream::backoff(failures, first, longest, None)
            });
            let checkout = self.0.root.join(agent);
            let changed = async {
                if unsupported {
                    self.0.env.server_changed(&checkout, server).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(wait) => {}
                () = changed => {}
            }
        }
        self.0.resources.mark_closed(&key);
        self.0.env.refresh();
    }

    /// Watches `agent`'s resource `trigger` once, until the watch ends:
    /// reads it as the watch starts, then each time it changes. Once it
    /// watches, `failures` starts over.
    async fn watch_once(
        &self,
        agent: &str,
        trigger: &str,
        kind: &TriggerKind,
        server: &str,
        uri: &str,
        failures: &mut u32,
    ) -> Result<(), WatchError> {
        let checkout = self.0.root.join(agent);
        let mut watch =
            self.0.env.watch_resource(&checkout, server, uri).await?;
        *failures = 0;
        self.0
            .resources
            .mark_open((agent.to_owned(), trigger.to_owned()));
        self.0
            .store
            .update(agent, |kept| {
                if let Some(watched) = kept.resources.get_mut(trigger) {
                    watched.error = None;
                }
            })
            .await
            .map_err(|e| WatchError::Failed(format!("{e:#}")))?;
        self.0.env.refresh();
        // What changed while it did not watch fires now.
        self.read_watched(agent, trigger, kind, &checkout, server, uri)
            .await?;
        while watch.changed().await {
            self.read_watched(agent, trigger, kind, &checkout, server, uri)
                .await?;
        }
        Ok(())
    }

    /// Reads `agent`'s watched resource and keeps its digest; queues an
    /// event when it differs from the last read, but not on the first.
    /// A read that fails says why on the agent's page; the watch goes
    /// on.
    async fn read_watched(
        &self,
        agent: &str,
        trigger: &str,
        kind: &TriggerKind,
        checkout: &Path,
        server: &str,
        uri: &str,
    ) -> Result<(), WatchError> {
        let read = self.0.env.read_resource(checkout, server, uri).await;
        let now = self.0.clock.now();
        self.0
            .store
            .update(agent, |kept| {
                let Some(watched) = kept.resources.get_mut(trigger) else {
                    return;
                };
                // It changed while it read: the new one starts afresh.
                if watched.kind != *kind {
                    return;
                }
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
                let id = resource::event_id(uri, &digest);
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
