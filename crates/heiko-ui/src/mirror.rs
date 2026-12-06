//! The window as phones mirror it (ADR 0046), the kernel's half: what
//! crosses to phones, what a phone may ask, and the window acting on it
//! as on its own. Whatever carries it to phones reaches the window only
//! through the [`App`] service this offers (heiko-phones).

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
    sync::Arc,
};

use gpui::Entity;
use heiko_crdt::canonical;
use heiko_ui_plugin::{
    app::{App, Feed, Reply, Sink, Up},
    wire::ViewKey,
};
use tokio::sync::mpsc;

use crate::{
    phones::PhoneUp,
    update::{HostUpdate, computer_only},
    workspace::{Workspace, WorkspaceEvent},
};

/// [`App`] on this computer: what plugins are given. What it is asked
/// waits for the window ([`Mirrored::attach`]).
pub struct Mirror {
    asks: mpsc::UnboundedSender<Ask>,
}

/// What the window is asked, on its own thread.
pub(crate) enum Ask {
    Mirrored(Option<Sink>),
    Snapshot(Reply),
    Event {
        device: String,
        event: WorkspaceEvent,
    },
    Views {
        device: String,
        keys: Vec<ViewKey>,
    },
    DropViews {
        device: String,
        keys: Vec<ViewKey>,
    },
    MerkleProbe {
        device: String,
        domain: heiko_crdt::sync::Domain,
        prefixes: Vec<heiko_crdt::merkle::NibblePrefix>,
    },
    MerkleFetch {
        device: String,
        domain: heiko_crdt::sync::Domain,
        keys: Vec<Vec<u8>>,
    },
    SyncClassA {
        device: String,
        state: Box<heiko_ui_remote::class_a::ClassAState>,
    },
    Seen(String),
    Left(String),
}

/// The window's half of a [`Mirror`]: what it was asked, and where what
/// it applies goes.
pub struct Mirrored {
    pub(crate) asked: mpsc::UnboundedReceiver<Ask>,
}

impl Mirror {
    pub fn new() -> (Arc<Self>, Mirrored) {
        let (asks, asked) = mpsc::unbounded_channel();
        (Arc::new(Self { asks }), Mirrored { asked })
    }

    fn ask(&self, ask: Ask) {
        // A window that closed asks nothing more.
        let _ = self.asks.send(ask);
    }
}

impl App for Mirror {
    fn mirror(&self, sink: Option<Sink>) {
        self.ask(Ask::Mirrored(sink));
    }

    fn snapshot(&self, reply: Reply) {
        self.ask(Ask::Snapshot(reply));
    }

    fn up(&self, device: &str, body: Vec<u8>) -> Up {
        let device = device.to_owned();
        match from_phone(body) {
            // The plugins' views a phone draws, built here for it, and
            // those it stopped drawing.
            Some(PhoneUp::Event(WorkspaceEvent::AskViews(keys))) => {
                self.ask(Ask::Views { device, keys })
            }
            Some(PhoneUp::Event(WorkspaceEvent::DropViews(keys))) => {
                self.ask(Ask::DropViews { device, keys })
            }
            Some(PhoneUp::Event(event)) => {
                self.ask(Ask::Event { device, event })
            }
            Some(PhoneUp::MerkleProbe { domain, prefixes }) => {
                self.ask(Ask::MerkleProbe {
                    device,
                    domain,
                    prefixes,
                })
            }
            Some(PhoneUp::MerkleFetch { domain, keys }) => {
                self.ask(Ask::MerkleFetch {
                    device,
                    domain,
                    keys,
                })
            }
            Some(PhoneUp::SyncClassA(state)) => {
                self.ask(Ask::SyncClassA { device, state })
            }
            Some(PhoneUp::Name(name)) => {
                self.ask(Ask::Seen(device));
                return Up::Renamed(name);
            }
            None => {}
        }
        Up::Taken
    }

    fn left(&self, device: &str) {
        self.ask(Ask::Left(device.to_owned()));
    }
}

impl Mirrored {
    /// Answers what the mirror is asked from `workspace`, and sends what
    /// it applies to the mirror's sink while it has one.
    pub fn attach(self, workspace: &Entity<Workspace>, cx: &mut gpui::App) {
        let Self { mut asked } = self;
        let sink: Rc<RefCell<Option<Sink>>> = Rc::default();
        let send = {
            let sink = Rc::clone(&sink);
            move |feed: Feed| {
                let target = sink.borrow().clone();
                if let Some(target) = target {
                    target(feed);
                }
            }
        };
        // Phones' views wait to be built again after what the host
        // applied: one rebuild for a burst of updates.
        let refreshing = Rc::new(Cell::new(false));

        // What the host applies goes to every phone; an answer to a
        // request goes to the phones there now, unnumbered and not kept.
        // After it, the views phones asked for are built again.
        let echo = send.clone();
        let echo_sink = Rc::clone(&sink);
        cx.subscribe(workspace, move |workspace, update: &HostUpdate, cx| {
            if echo_sink.borrow().is_some()
                && let Some(body) = to_phones(update)
            {
                echo(Feed {
                    body,
                    transient: transient(update),
                    target: None,
                });
            }
            if !matches!(update, HostUpdate::Views { .. })
                && !matches!(
                    update,
                    HostUpdate::Event(ev)
                        if Workspace::is_streaming_delta(ev)
                )
            {
                refresh_views(&refreshing, &echo, &workspace, cx);
            }
        })
        .detach();

        // A phone's click, command or key: carried out here, and what is
        // for its window goes back to it.
        cx.subscribe(workspace, |workspace, event: &WorkspaceEvent, cx| {
            if let WorkspaceEvent::PluginCall {
                id,
                plugin,
                origin,
                layout,
                call,
            } = event
            {
                workspace.update(cx, |ws, cx| {
                    ws.answer_call(*id, plugin, origin, *layout, call, cx)
                });
            }
        })
        .detach();

        // Periodic BLAKE3 Merkle root heartbeat while mirrored so any subtle
        // host/phone drift self-heals via `MerkleProbe`/`MerkleFetch` and
        // `SyncClassA`.
        let heartbeat: Rc<RefCell<Option<gpui::Task<()>>>> = Rc::default();
        let devices: Rc<RefCell<BTreeSet<String>>> = Rc::default();
        let workspace = workspace.downgrade();
        cx.spawn(async move |cx| {
            while let Some(ask) = asked.recv().await {
                let Some(workspace) = workspace.upgrade() else {
                    return;
                };
                cx.update(|cx| {
                    answer(
                        ask, &sink, &send, &heartbeat, &devices, &workspace, cx,
                    )
                });
            }
        })
        .detach();
    }
}

/// Interval between periodic BLAKE3 root heartbeats while mirrored.
const HEARTBEAT_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(30);

/// A mirror of `workspace`, for a window with no host of its own.
pub fn app(workspace: &Entity<Workspace>, cx: &mut gpui::App) -> Arc<dyn App> {
    let (mirror, mirrored) = Mirror::new();
    mirrored.attach(workspace, cx);
    mirror
}

/// Answers `device`'s anti-entropy ask ([`answer_phone`]) to it alone.
fn answer_device(
    workspace: &Entity<Workspace>,
    devices: &Rc<RefCell<BTreeSet<String>>>,
    send: &(impl Fn(Feed) + Clone + 'static),
    device: String,
    up: PhoneUp,
    cx: &mut gpui::App,
) {
    devices.borrow_mut().insert(device.clone());
    let answer =
        workspace.update(cx, |ws, cx| answer_phone(ws, &device, up, cx));
    if let Some(body) = answer.and_then(to_phones_owned) {
        send(Feed {
            body,
            transient: true,
            target: Some(device),
        });
    }
}

fn answer(
    ask: Ask,
    sink: &Rc<RefCell<Option<Sink>>>,
    send: &(impl Fn(Feed) + Clone + 'static),
    heartbeat: &Rc<RefCell<Option<gpui::Task<()>>>>,
    devices: &Rc<RefCell<BTreeSet<String>>>,
    workspace: &Entity<Workspace>,
    cx: &mut gpui::App,
) {
    match ask {
        Ask::Mirrored(next) => {
            let on = next.is_some();
            *sink.borrow_mut() = next;
            if !on {
                devices.borrow_mut().clear();
            }
            workspace.update(cx, |ws, _| {
                ws.set_mirrored(on);
                if !on {
                    ws.forget_views();
                }
            });
            if on {
                let weak = workspace.downgrade();
                let send = send.clone();
                let devices = Rc::clone(devices);
                let task = cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(HEARTBEAT_INTERVAL)
                            .await;
                        let Some(ws) = weak.upgrade() else { return };
                        let mut targets: BTreeSet<String> =
                            devices.borrow().clone();
                        let roots = ws.read_with(cx, |ws, _| {
                            targets.extend(ws.phone_view_devices());
                            let list: Vec<String> =
                                targets.into_iter().collect();
                            ws.root_digests_for_phones(&list)
                        });
                        for (device, root) in roots {
                            if let Some(body) =
                                to_phones_owned(HostUpdate::RootHeartbeat(root))
                            {
                                send(Feed {
                                    body,
                                    transient: true,
                                    target: Some(device),
                                });
                            }
                        }
                    }
                });
                *heartbeat.borrow_mut() = Some(task);
            } else {
                heartbeat.borrow_mut().take();
            }
        }
        Ask::Snapshot(reply) => reply(snapshot(workspace.read(cx))),
        Ask::Seen(device) => {
            devices.borrow_mut().insert(device);
        }
        Ask::Event { device, event } => {
            devices.borrow_mut().insert(device);
            workspace.update(cx, |_, cx| cx.emit(event));
        }
        Ask::Views { device, keys } => {
            devices.borrow_mut().insert(device.clone());
            let answers =
                workspace.update(cx, |ws, _| ws.ask_views(&device, keys));
            if let Some(body) = to_phones(&answers) {
                send(Feed {
                    body,
                    transient: true,
                    target: Some(device),
                });
            }
        }
        Ask::DropViews { device, keys } => {
            devices.borrow_mut().insert(device.clone());
            workspace.update(cx, |ws, _| ws.drop_views(&device, &keys));
        }
        Ask::MerkleProbe {
            device,
            domain,
            prefixes,
        } => answer_device(
            workspace,
            devices,
            send,
            device,
            PhoneUp::MerkleProbe { domain, prefixes },
            cx,
        ),
        Ask::MerkleFetch {
            device,
            domain,
            keys,
        } => answer_device(
            workspace,
            devices,
            send,
            device,
            PhoneUp::MerkleFetch { domain, keys },
            cx,
        ),
        Ask::SyncClassA { device, state } => answer_device(
            workspace,
            devices,
            send,
            device,
            PhoneUp::SyncClassA(state),
            cx,
        ),
        Ask::Left(device) => {
            devices.borrow_mut().remove(&device);
            workspace.update(cx, |ws, _| ws.forget_phone(&device));
        }
    }
}

/// Builds the views phones asked for again once what the host applies
/// now is in, and sends those that changed.
fn refresh_views(
    refreshing: &Rc<Cell<bool>>,
    send: &(impl Fn(Feed) + Clone + 'static),
    workspace: &Entity<Workspace>,
    cx: &mut gpui::App,
) {
    if refreshing.replace(true) {
        return;
    }
    let (refreshing, send, workspace) =
        (refreshing.clone(), send.clone(), workspace.downgrade());
    cx.defer(move |cx| {
        refreshing.set(false);
        let changed = workspace
            .update(cx, |ws, _| ws.refresh_views())
            .ok()
            .flatten();
        if let Some(body) = changed.as_ref().and_then(to_phones) {
            send(Feed {
                body,
                transient: true,
                target: None,
            });
        }
    });
}

/// What phones are sent of `update`: all but onboarding, which stays
/// on the computer, and what plugins only the computer may reach keep
/// (`HostUpdate::for_phones`).
pub fn to_phones(update: &HostUpdate) -> Option<Vec<u8>> {
    if matches!(update, HostUpdate::Setup(_)) {
        return None;
    }
    to_phones_owned(update.clone())
}

/// Owned counterpart to [`to_phones`], avoiding an extra clone when the caller
/// already holds an owned [`HostUpdate`] (such as `snapshot`).
pub fn to_phones_owned(update: HostUpdate) -> Option<Vec<u8>> {
    if matches!(update, HostUpdate::Setup(_)) {
        return None;
    }
    canonical::encode_wire(&update.for_phones()?)
        .inspect_err(|error| {
            eprintln!("heiko-ui: cannot send an update: {error}")
        })
        .ok()
}

/// Whether `update` answers a request, which a phone that missed it
/// asks again: an image's bytes, a plugin's reply. Not kept for phones
/// that come back, so the feed holds no image.
pub fn transient(update: &HostUpdate) -> bool {
    matches!(
        update,
        HostUpdate::Picture { .. }
            | HostUpdate::PluginReply { .. }
            | HostUpdate::PluginFetched { .. }
            | HostUpdate::Views { .. }
            | HostUpdate::Called { .. }
            | HostUpdate::MerkleReply { .. }
            | HostUpdate::MerklePut { .. }
            | HostUpdate::RootHeartbeat(..)
    )
}

/// The computer's answer to a phone's anti-entropy ask (ADR 0072 §6),
/// for that phone alone: a probe's summaries and a fetch's leaves, of
/// what `device` is shown, or, for its whole Class A state, the join of
/// it into the computer's, which the host hears of too. Nothing for any
/// other ask.
pub fn answer_phone(
    ws: &mut Workspace,
    device: &str,
    up: PhoneUp,
    cx: &mut gpui::Context<Workspace>,
) -> Option<HostUpdate> {
    match up {
        PhoneUp::MerkleProbe { domain, prefixes } => {
            let answers = ws
                .class_b_merkle_for(device)
                .answer_probe(domain, &prefixes);
            Some(HostUpdate::MerkleReply { domain, answers })
        }
        PhoneUp::MerkleFetch { domain, keys } => {
            let (entries, deleted) =
                ws.class_b_merkle_for(device).answer_fetch(domain, &keys);
            Some(HostUpdate::MerklePut {
                domain,
                entries,
                deleted,
            })
        }
        PhoneUp::SyncClassA(state) => {
            cx.emit(WorkspaceEvent::SyncClassA(state.clone()));
            ws.apply(HostUpdate::ClassADelta(state), cx);
            Some(HostUpdate::ClassADelta(Box::new(ws.crdt().clone())))
        }
        PhoneUp::Event(_) | PhoneUp::Name(_) => None,
    }
}

/// What a phone that needs everything is sent: what `workspace` shows.
pub fn snapshot(workspace: &Workspace) -> Vec<Vec<u8>> {
    to_phones_owned(workspace.snapshot()).into_iter().collect()
}

/// What a phone sent, if it is something a phone may ask. Nothing of a
/// plugin only the computer may reach gets through: no request to it,
/// and none of its entries in a phone's Class A state.
pub fn from_phone(body: Vec<u8>) -> Option<PhoneUp> {
    let blocked = |event: &WorkspaceEvent| {
        !event.from_phone() || event.plugin().is_some_and(computer_only)
    };
    match canonical::decode::<PhoneUp>(&body) {
        Ok(PhoneUp::Event(ref event)) if blocked(event) => None,
        Ok(PhoneUp::SyncClassA(mut state)) => {
            state.strip_for_phones(computer_only);
            Some(PhoneUp::SyncClassA(state))
        }
        Ok(PhoneUp::Event(WorkspaceEvent::SyncClassA(mut state))) => {
            state.strip_for_phones(computer_only);
            Some(PhoneUp::Event(WorkspaceEvent::SyncClassA(state)))
        }
        Ok(up) => Some(up),
        Err(error) => {
            eprintln!("heiko-ui: a phone sent what heiko cannot read: {error}");
            None
        }
    }
}
