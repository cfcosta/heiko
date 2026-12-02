//! Thin GPUI frontend adapter bridging a desktop [`Workspace`] to
//! [`Host::drive`]'s pure-Tokio event loop (ADR 0028).

use std::sync::Arc;

use gpui::{App, Entity};
use heiko_agent::event::RunEvent;
use tokio::sync::mpsc;

use super::{
    Host,
    driver::{HostChannels, HostOut, recv_until_closed},
};
use crate::{
    update::HostUpdate,
    workspace::{Workspace, WorkspaceEvent},
};

impl Host {
    /// Wires the host to a desktop GPUI workspace: its events drive
    /// [`Host::drive`], and the host's [`HostOut`] updates drive the
    /// workspace. Loads history first.
    pub fn attach(
        self,
        workspace: &Entity<Workspace>,
        events: mpsc::UnboundedReceiver<RunEvent>,
        cx: &mut App,
    ) -> Arc<Host> {
        let (
            host,
            HostChannels {
                events_tx,
                mut updates_rx,
                mirrored,
                closed,
            },
        ) = self.drive(events);
        let attached = host.clone();

        // Seed plugins' UI state and Class A CRDT state synchronously so the
        // workspace has them immediately upon return (ADR 0045, ADR 0072).
        workspace.update(cx, |ws, cx| {
            ws.apply(HostUpdate::UiState(host.ui_state()), cx);
            let crdt = host.crdt_state();
            if !crdt.is_empty() {
                ws.apply(HostUpdate::ClassADelta(Box::new(crdt)), cx);
            }
        });

        // Finished forks say whether they would land cleanly.
        super::forecast::follow(&host, workspace, cx);

        // The window as phones mirror it (heiko-phones carries it).
        if let Some(mirrored) = mirrored {
            mirrored.attach(workspace, cx);
        }

        // Forward every WorkspaceEvent into the pure-Tokio host driver.
        cx.subscribe(workspace, move |_, event: &WorkspaceEvent, _| {
            events_tx.send(event.clone());
        })
        .detach();

        // Cancel background host loops as soon as the workspace is released
        // so closed hosts never leak their Tokio runtime or SQLite threads.
        {
            let closed = closed.clone();
            cx.observe_release(workspace, move |_, _| closed.cancel())
                .detach();
        }

        // Drain HostOut updates on the GPUI thread, coalescing consecutive
        // streaming deltas into a single `workspace.update` pass.
        let workspace = workspace.downgrade();
        cx.spawn(async move |cx| {
            let mut next_out: Option<(HostOut, Option<super::Job>)> = None;
            loop {
                let (item, _guard) = match next_out.take() {
                    Some(item) => item,
                    None => match recv_until_closed(&mut updates_rx, &closed)
                        .await
                    {
                        Some(item) => item,
                        None => break,
                    },
                };
                match item {
                    HostOut::Streamed(ev)
                        if Workspace::is_streaming_delta(&ev) =>
                    {
                        let mut batch = Vec::with_capacity(8);
                        let mut guards = Vec::with_capacity(8);
                        batch.push(ev);
                        while batch.len() < 32 {
                            match updates_rx.try_recv() {
                                Ok((HostOut::Streamed(more), g))
                                    if Workspace::is_streaming_delta(&more) =>
                                {
                                    batch.push(more);
                                    guards.push(g);
                                }
                                Ok(other) => {
                                    next_out = Some(other);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        if workspace
                            .update(cx, |ws, cx| {
                                for ev in batch {
                                    ws.apply_streamed(ev, cx);
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                        drop(guards);
                    }
                    HostOut::Streamed(ev) => {
                        if workspace
                            .update(cx, |ws, cx| ws.apply_streamed(ev, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    HostOut::Update(update) => {
                        if workspace
                            .update(cx, |ws, cx| ws.apply(update, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    HostOut::Steer { run, text, done } => {
                        let said = workspace
                            .update(cx, |ws, cx| ws.say(&run, text, cx));
                        let Ok(said) = said else {
                            break;
                        };
                        let _ = done.send(if said {
                            Ok(())
                        } else {
                            Err(anyhow::anyhow!(
                                "That chat landed or was dropped"
                            ))
                        });
                    }
                    HostOut::OpenUrl(url) => {
                        cx.update(|cx| cx.open_url(&url));
                    }
                    HostOut::ConflictsOnMain { main, repo, files } => {
                        if let Some(hook) = host.conflicts_hook.clone() {
                            cx.update(|cx| hook(&main, &repo, &files, cx));
                        }
                    }
                }
            }
            drop(host);
        })
        .detach();

        attached
    }
}
