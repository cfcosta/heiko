//! The phone's side (decision 0013): in place of a host, a remote pairs
//! with the heiko on a computer, applies what that heiko's host applies, and
//! sends up what the person does here.
//!
//! Architecture (ADR 0028):
//! - [`machine`] (`RemoteMachine`): pure synchronous sans-IO `statig` state
//!   machine owning pairing + session generation numbering (`From`), `TRIES`
//!   consecutive failure tracking, QR vs typed-code fingerprint confirmation,
//!   credential revocation/forget cleanup, durable [`heiko_remote::outbox::Outbox`]
//!   sequencing and `Taken(seq)` pruning, and Class A/Class B BLAKE3 Merkle
//!   anti-entropy sync triggers.
//! - [`driver`] ([`drive`] / [`RemoteChannels`]): pure-Tokio channel driver
//!   with zero GPUI dependency, symmetric to `Host::drive`.
//! - [`connect`]: thin GPUI frontend adapter bridging a [`Workspace`] entity
//!   to [`drive`].

use gpui::{App, Entity};
pub use heiko_ui_state::remote::{
    CREDENTIALS_FILE,
    DriverCommand,
    From,
    MachineEvent,
    MachineStep,
    PairedSession,
    PairingState,
    Platform,
    RemoteChannels,
    RemoteEventsTx,
    RemoteHandle,
    RemoteMachine,
    RemoteOut,
    SessionFailure,
    SessionState,
    TRIES,
    computer_of,
    drive,
    driver,
    failure_message,
    load,
    machine,
    persists_replica,
    reconnect_failure_message,
    retry_backoff,
    store,
    store_async,
    to_computer,
    updates,
};

use crate::workspace::{Workspace, WorkspaceEvent};

/// Connects `workspace` to the computer this phone paired with, or opens
/// pairing if it has none. Thin GPUI adapter over [`drive`].
pub fn connect(
    platform: Platform,
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    let RemoteChannels {
        events_tx,
        mut updates_rx,
        blobs,
        handle,
    } = match drive(platform) {
        Ok(channels) => channels,
        Err(error) => {
            workspace.update(cx, |ws, cx| {
                ws.show_alert(
                    "heiko could not start its network",
                    error.to_string(),
                    cx,
                )
            });
            return;
        }
    };

    // The phone draws plugins' views as the computer builds them (ADR 0046).
    workspace.update(cx, |ws, _| {
        ws.draw_remote_views();
        ws.set_blob_cache(blobs);
    });

    // Apply all pre-enqueued cold-start outputs synchronously so the workspace
    // has its restored replica / Class A CRDT, phone name, and initial pairing
    // route immediately upon return.
    while let Ok(out) = updates_rx.try_recv() {
        apply_out(workspace, &events_tx, out, cx);
    }

    {
        let events_tx = events_tx.clone();
        cx.subscribe(
            workspace,
            move |workspace, event: &WorkspaceEvent, cx| {
                events_tx.send(event.clone());
                if event.from_phone() && event.class_a_stamp().is_some() {
                    events_tx
                        .save_replica(workspace.read(cx).persisted_replica());
                }
            },
        )
        .detach();
    }

    // The remote lives as long as its window: once the window is gone,
    // stop background tasks, close live sockets, and flush pending CBOR.
    {
        let handle = handle.clone();
        cx.observe_release(workspace, move |_, _| {
            handle.stop();
        })
        .detach();
    }

    let entity = workspace.downgrade();
    cx.spawn(async move |cx| {
        let _handle = handle;
        while let Some(out) = updates_rx.recv().await {
            let alive = cx.update(|cx| {
                let workspace = entity.upgrade()?;
                apply_out(&workspace, &events_tx, out, cx);
                Some(())
            });
            if alive.is_none() {
                return;
            }
        }
    })
    .detach();
}

fn apply_out(
    workspace: &Entity<Workspace>,
    events_tx: &RemoteEventsTx,
    out: RemoteOut,
    cx: &mut App,
) {
    match out {
        RemoteOut::PhoneName(name) => {
            workspace.update(cx, |ws, cx| ws.set_phone_name(name, cx));
        }
        RemoteOut::RestoreReplica(replica) => {
            workspace.update(cx, |ws, cx| ws.restore_replica(*replica, cx));
        }
        RemoteOut::RestoreClassA(class_a) => {
            workspace.update(cx, |ws, cx| ws.restore_class_a(*class_a, cx));
        }
        RemoteOut::ResetCrdt => {
            workspace.update(cx, |ws, _| ws.reset_crdt());
        }
        RemoteOut::StartPairing(step) => {
            workspace.update(cx, |ws, cx| ws.start_pairing(step, cx));
        }
        RemoteOut::Pairing(update) => {
            workspace.update(cx, |ws, cx| ws.update_pairing(update, cx));
        }
        RemoteOut::NavigateBack => {
            workspace.update(cx, |ws, cx| ws.back(cx));
        }
        RemoteOut::Host(update) => {
            workspace.update(cx, |ws, cx| ws.apply(update, cx));
        }
        RemoteOut::RootHeartbeat(host_root) => {
            for ask in workspace.read(cx).heartbeat_asks(&host_root) {
                events_tx.send_up(ask);
            }
        }
        RemoteOut::MerkleReply { domain, answers } => {
            let (asks, changed) = workspace.update(cx, |ws, cx| {
                ws.take_merkle_reply(domain, &answers, cx)
            });
            if changed {
                events_tx.save_replica(workspace.read(cx).persisted_replica());
            }
            for ask in asks {
                events_tx.send_up(ask);
            }
        }
        RemoteOut::MerklePut {
            domain,
            entries,
            deleted,
        } => {
            workspace.update(cx, |ws, cx| {
                ws.take_merkle_put(domain, entries, &deleted, cx);
            });
        }
        RemoteOut::PersistReplica => {
            events_tx.save_replica(workspace.read(cx).persisted_replica());
        }
        RemoteOut::Alert { title, message } => {
            workspace.update(cx, |ws, cx| ws.show_alert(title, message, cx));
        }
    }
}
