//! End-to-end differential Hegel state machine comparing a desktop host
//! `Workspace` against genuine remote-view (pluginless) phone `Workspace`s
//! over the real `heiko-remote` `Feed`, `Outbox`, JSON wire encoding, and
//! `HostUpdate::for_phones()` stripping.
//!
//! Covers every host-vs-phone divergence seam:
//! - Live `RunEvent::PluginReport`, `PluginFold`, `PluginRestate`, and
//!   `ContextRewritten` folding (`Item::Anchor`, `Item::Rewrite`, card
//!   marks/anchors/cuts/drops) via `HostUpdate::PluginFolded`, ensuring
//!   `run.items` and `AtKey` indices stay 1:1 with desktop.
//! - `HostUpdate::for_phones()` stripping of computer-only plugins
//!   (`heiko-chatgpt`) across `Repo.plugins`, `Catalog.jobs`, `UiState`,
//!   `PluginFolded`, and `Called` (`Request::Reveal`/`Open`).
//! - `ViewCache` + `Workspace::run_pane` first-open non-auto-open,
//!   dynamic zoom/width layout transitions, async `Views` loss across
//!   disconnects, and snapshot resyncs.
//! - Multi-step `PluginCall` -> sync `Called` + async `PluginReply`
//!   `Called`, host broadcast non-echo (`CloseRun`/`PreviewLanding`),
//!   `HostUpdate::Dropped` non-hijack, and `PreparePullRequest` failure.
//! - Projects (ADR 0075): the world is several projects of one to three
//!   repositories each, with runs across them. The person hides a
//!   project, renames one or removes a repository from one, on the
//!   computer or on a phone, connected or not; the host lists a new
//!   repository in a project, moves one to another project and starts
//!   runs anywhere. On every device, at every step, every repository is
//!   in exactly one project and a project's runs are those of its
//!   repositories; a hidden project's runs leave the sidebar and search
//!   and stay in History; and once everything arrived the phones'
//!   catalogs are the computer's.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};

use gpui::{Context, Entity, TestAppContext, VisualTestContext, px, size};
use hegel::{
    HealthCheck,
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_agent::{
    event::RunEvent,
    plugin::Trigger,
    tool::{RunId, ToolOutput},
};
use heiko_remote::{
    Down,
    FeedCursor,
    Up,
    feed::{Feed, Joined},
    outbox::Outbox,
};
use heiko_ui::mirror;
use heiko_ui_plugin::{
    OutputCut,
    PluginValue,
    Point,
    PointCx,
    points::{self, AtRun},
    wire::{Built, Contributed, View, ViewKey, Wired},
};
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::{Catalog, Repo},
    pairing::{Computer, PairingUpdate},
    phones::PhoneUp,
    plugins::Origin as CallOrigin,
    pull_request::PrState,
    remote,
    route::Route,
    update::HostUpdate,
    view::{Item, Origin, RunView},
    workspace::Synced,
};
use serde_json::{Value, json};

use crate::common::projects::{
    self,
    World,
    assert_one_project_each,
    assert_projects_hold,
};

const REPO: &str = "app";
const MAIN: &str = "main-run";
const FORK: &str = "fork-run";
const PHONES: usize = 2;
const SECRET_MARKER: &str = "COMPUTER-ONLY-SECRET-XYZ";

fn main_id() -> RunId {
    RunId(MAIN.into())
}

fn fork_id() -> RunId {
    RunId(FORK.into())
}

fn base_catalog() -> Catalog {
    Catalog {
        repos: vec![Repo {
            main: Some(main_id()),
            ..Repo::new(REPO, "")
        }],
        ..Default::default()
    }
}

fn computer_info() -> Computer {
    Computer {
        name: "desk".into(),
        address: heiko_remote::Address {
            host: "127.0.0.1".into(),
            port: heiko_remote::Address::DEFAULT_PORT,
        },
        fingerprint: heiko_remote::Fingerprint([9; 32]),
        via: None,
    }
}

struct PhoneWire {
    conn: Option<usize>,
    last_seq: Option<FeedCursor>,
    waiting_snapshot: bool,
    down: VecDeque<Down>,
    views_down: VecDeque<HostUpdate>,
    outbox: Outbox,
    up: VecDeque<Up>,
    echoed_host_events: Vec<String>,
}

impl PhoneWire {
    fn new() -> Self {
        Self {
            conn: None,
            last_seq: None,
            waiting_snapshot: false,
            down: VecDeque::new(),
            views_down: VecDeque::new(),
            outbox: Outbox::new(0),
            up: VecDeque::new(),
            echoed_host_events: Vec::new(),
        }
    }
}

struct Wire {
    /// Small keep window (24) so replay overflow -> Snapshot resync is hit
    /// frequently inside short traces.
    feed: Feed<usize>,
    next_conn: usize,
    phones: Vec<PhoneWire>,
}

impl Wire {
    fn new() -> Self {
        Self {
            feed: Feed::keeping(0, 24),
            next_conn: 1,
            phones: (0..PHONES).map(|_| PhoneWire::new()).collect(),
        }
    }

    fn broadcast_update(&mut self, update: &HostUpdate) {
        let Some(body) = mirror::to_phones(update) else {
            return;
        };
        let (down, to) = self.feed.broadcast(heiko_remote::Payload::new(body));
        for conn in to {
            if let Some(phone) =
                self.phones.iter_mut().find(|p| p.conn == Some(conn))
            {
                phone.down.push_back(down.clone());
            }
        }
    }

    fn broadcast_views(&mut self, update: HostUpdate) {
        // `HostUpdate::Views` crosses as a transient broadcast: lost while
        // disconnected, and stripped of computer-only plugins.
        let Some(filtered) = update.for_phones() else {
            return;
        };
        for phone in &mut self.phones {
            if phone.conn.is_some() && !phone.waiting_snapshot {
                phone.views_down.push_back(filtered.clone());
            }
        }
    }

    fn connect(&mut self, idx: usize) {
        let conn = self.next_conn;
        self.next_conn += 1;
        let last = self.phones[idx].last_seq;
        let joined = self.feed.join(conn, last);
        let phone = &mut self.phones[idx];
        phone.conn = Some(conn);
        phone.down.clear();
        phone.views_down.clear();
        match joined {
            Joined::Replay(missed) => {
                phone.waiting_snapshot = false;
                phone.down.extend(missed);
            }
            Joined::NeedSnapshot => {
                phone.waiting_snapshot = true;
            }
        }
        // Re-enqueue unacked outbox items on reconnect.
        phone.up.clear();
        for up in phone.outbox.pending() {
            phone.up.push_back(up);
        }
    }

    fn disconnect(&mut self, idx: usize) {
        if let Some(conn) = self.phones[idx].conn.take() {
            self.feed.leave(conn);
        }
        self.phones[idx].down.clear();
        self.phones[idx].views_down.clear();
        self.phones[idx].up.clear();
        self.phones[idx].waiting_snapshot = false;
    }
}

struct Device {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    width: f32,
}

impl Device {
    fn read<R>(&self, f: impl FnOnce(&Workspace) -> R) -> R {
        self.ws.read_with(&self.cx, |ws, _| f(ws))
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> R,
    ) -> R {
        self.ws.update(&mut self.cx, f)
    }

    fn synced(&self) -> Synced {
        self.read(Workspace::synced)
    }
}

fn drawn<'c, Cx: PointCx, Out: Wired>(
    ws: &Workspace,
    point: Point<Cx, Out>,
    at: impl Fn(&str) -> Option<&'c Cx>,
) -> Built {
    let outs = ws
        .contributions_named(point, at)
        .into_iter()
        .map(|(plugin, out)| Contributed {
            plugin: plugin.to_owned(),
            out: out.to_wire().unwrap(),
        })
        .collect();
    Built::Outs { outs }
}

struct HostPhoneParity {
    computer: Device,
    phones: Vec<Device>,
    wire: Rc<RefCell<Wire>>,
    calls: Vec<String>,
    seq: u64,
    pane_fresh: u64,
    fork_alive: bool,
    pr_open_on: Option<usize>,
    pending_async_replies: VecDeque<(usize, u64, String)>,
    /// Records folded into `MAIN` for `heiko-luau-plugins` so `PluginRestate`
    /// can restate them accurately.
    luau_records: Vec<Value>,
}

impl HostPhoneParity {
    /// One project of one repository, with its main chat and a fork.
    fn new() -> Self {
        Self::in_world(None)
    }

    /// The same, with `world`'s projects, repositories and runs after
    /// it.
    fn in_world(world: Option<World>) -> Self {
        heiko::install();
        let mut app = TestAppContext::single();
        app.update(heiko_ui_remote::init);

        let wire = Rc::new(RefCell::new(Wire::new()));

        let main_run =
            RunView::new(main_id(), "main", "coder", "gpt-5.5").in_repo(REPO);
        let fork_run = RunView::new(fork_id(), "fork", "coder", "gpt-5.5")
            .in_repo(REPO)
            .with_origin(Origin::Fork {
                from: main_id(),
                turn: 0,
            });
        let (catalog, runs) = (base_catalog(), vec![main_run, fork_run]);
        let (catalog, runs) = match world {
            Some(world) => {
                let world = world.after(catalog, runs);
                (world.catalog, world.runs)
            }
            None => (catalog, runs),
        };
        let comp_win = app.add_window(|window, cx| {
            Workspace::new("heiko", runs, catalog, window, cx)
        });
        let comp_ws = comp_win.root(&mut app).unwrap();
        let mut comp_cx = VisualTestContext::from_window(comp_win.into(), &app);
        comp_cx.simulate_resize(size(px(1280.), px(900.)));

        let mirror_wire = wire.clone();
        let crdt_wire = wire.clone();
        comp_ws.update(&mut comp_cx, |ws, cx| {
            ws.set_mirrored(true);
            ws.navigate(Route::Run(main_id()), cx);
            cx.subscribe_self(move |_, update: &HostUpdate, _| {
                if matches!(update, HostUpdate::Views { .. }) {
                    mirror_wire.borrow_mut().broadcast_views(update.clone());
                } else {
                    mirror_wire.borrow_mut().broadcast_update(update);
                }
            })
            .detach();
            cx.subscribe_self(move |_, event: &WorkspaceEvent, _| {
                if let Some((_, Some(delta))) = event.class_a_stamp() {
                    crdt_wire.borrow_mut().broadcast_update(
                        &HostUpdate::ClassADelta(Box::new(delta)),
                    );
                }
            })
            .detach();
        });
        comp_cx.run_until_parked();

        let mut phones = Vec::with_capacity(PHONES);
        for idx in 0..PHONES {
            let mut papp = app.clone();
            let pwin = papp.add_window(|window, cx| {
                Workspace::new(
                    "phone",
                    Vec::new(),
                    Catalog::default(),
                    window,
                    cx,
                )
            });
            let pws = pwin.root(&mut papp).unwrap();
            let mut pcx = VisualTestContext::from_window(pwin.into(), &papp);
            pcx.simulate_resize(size(px(390.), px(844.)));

            let up_wire = wire.clone();
            pws.update(&mut pcx, |ws, cx| {
                ws.draw_remote_views();
                cx.subscribe_self(move |_, event: &WorkspaceEvent, _| {
                    if matches!(
                        event,
                        WorkspaceEvent::CloseRun { .. }
                            | WorkspaceEvent::PreviewLanding { .. }
                    ) {
                        up_wire.borrow_mut().phones[idx]
                            .echoed_host_events
                            .push(format!("{event:?}"));
                    }
                    if !event.from_phone() {
                        return;
                    }
                    let up = PhoneUp::Event(event.clone());
                    let Some(body) = remote::to_computer(&up) else {
                        return;
                    };
                    let mut w = up_wire.borrow_mut();
                    let p = &mut w.phones[idx];
                    let msg = p.outbox.push(body);
                    if p.conn.is_some() {
                        p.up.push_back(msg);
                    }
                })
                .detach();
            });
            pcx.run_until_parked();
            wire.borrow_mut().connect(idx);
            phones.push(Device {
                ws: pws,
                cx: pcx,
                width: 390.,
            });
        }

        let mut machine = Self {
            computer: Device {
                ws: comp_ws,
                cx: comp_cx,
                width: 1280.,
            },
            phones,
            wire,
            calls: Vec::new(),
            seq: 0,
            pane_fresh: 0,
            fork_alive: true,
            pr_open_on: None,
            pending_async_replies: VecDeque::new(),
            luau_records: Vec::new(),
        };
        machine.deliver_snapshots();
        machine
    }

    fn deliver_snapshots(&mut self) {
        let mut waiting = Vec::new();
        {
            let w = self.wire.borrow();
            for (idx, phone) in w.phones.iter().enumerate() {
                if phone.waiting_snapshot
                    && let Some(conn) = phone.conn
                {
                    waiting.push((idx, conn));
                }
            }
        }
        if waiting.is_empty() {
            return;
        }
        let bodies: Vec<heiko_remote::Payload> = self
            .computer
            .read(mirror::snapshot)
            .into_iter()
            .map(heiko_remote::Payload::new)
            .collect();
        let mut w = self.wire.borrow_mut();
        for (idx, conn) in waiting {
            if let Some(down) = w.feed.snapshot(conn, bodies.clone()) {
                w.phones[idx].waiting_snapshot = false;
                w.phones[idx].down.push_back(down);
            }
        }
    }

    fn refresh_computer_views(&mut self) {
        let pushed = self.computer.update(|ws, _| ws.refresh_views());
        if let Some(update) = pushed {
            self.wire.borrow_mut().broadcast_views(update);
        }
    }

    fn deliver_one_down(&mut self, idx: usize) -> bool {
        self.deliver_snapshots();
        let next = self.wire.borrow_mut().phones[idx].down.pop_front();
        let Some(down) = next else {
            return false;
        };
        if let Some(seq) = down.seq() {
            let mut wire = self.wire.borrow_mut();
            let cursor = wire.feed.cursor(seq);
            wire.phones[idx].last_seq = Some(cursor);
        }
        if let Down::Ack { up } = down {
            self.wire.borrow_mut().phones[idx].outbox.taken(up);
            return true;
        }
        for update in remote::updates(down) {
            self.phones[idx].update(|ws, cx| ws.apply(update, cx));
        }
        self.phones[idx].cx.run_until_parked();
        true
    }

    fn deliver_one_views(&mut self, idx: usize) -> bool {
        let next = self.wire.borrow_mut().phones[idx].views_down.pop_front();
        let Some(update) = next else {
            return false;
        };
        self.phones[idx].update(|ws, cx| ws.apply(update, cx));
        self.phones[idx].cx.run_until_parked();
        true
    }

    fn deliver_one_up(&mut self, idx: usize) -> bool {
        let next = {
            let mut w = self.wire.borrow_mut();
            if w.phones[idx].conn.is_none() {
                return false;
            }
            w.phones[idx].up.pop_front()
        };
        let Some(Up::Up { id, body }) = next else {
            return false;
        };
        self.wire.borrow_mut().phones[idx].outbox.taken(id);
        let Some(PhoneUp::Event(event)) = mirror::from_phone(body.into_vec())
        else {
            return true;
        };
        let device = format!("phone-{idx}");
        match event {
            WorkspaceEvent::AskViews(keys) => {
                let answers =
                    self.computer.update(|ws, _| ws.ask_views(&device, keys));
                self.wire.borrow_mut().broadcast_views(answers);
            }
            WorkspaceEvent::DropViews(keys) => {
                self.computer.update(|ws, _| ws.drop_views(&device, &keys));
            }
            WorkspaceEvent::PluginCall {
                id,
                plugin,
                origin,
                layout,
                call,
            } => {
                self.computer.update(|ws, cx| {
                    ws.answer_call(id, &plugin, &origin, layout, &call, cx)
                });
                self.computer.cx.run_until_parked();
            }
            WorkspaceEvent::Ui { event, class_a } => {
                self.computer.update(|ws, cx| {
                    ws.apply(HostUpdate::Ui(event), cx);
                    if let Some(delta) = class_a.and_then(|s| s.delta) {
                        ws.apply(HostUpdate::ClassADelta(delta), cx);
                    }
                });
                self.refresh_computer_views();
            }
            // What the host does with a project request: the hiding
            // joins what every interface shares, the list changes, and
            // a new catalog goes out.
            WorkspaceEvent::HideProject { project, class_a } => {
                if let Some(delta) = class_a.and_then(|s| s.delta) {
                    self.computer.update(|ws, cx| {
                        ws.apply(HostUpdate::ClassADelta(delta), cx)
                    });
                }
                self.host_lists(|catalog| {
                    projects::host::hide(catalog, &project)
                });
            }
            WorkspaceEvent::RenameProject { project, name } => {
                self.host_lists(|catalog| {
                    projects::host::rename(catalog, &project, &name)
                });
            }
            WorkspaceEvent::RemoveRepo { repo } => {
                self.host_lists(|catalog| {
                    projects::host::remove_repo(catalog, &repo);
                });
            }
            _ => {}
        }
        true
    }

    /// The host changes its list with `change` and sends the catalog it
    /// has then, changed or not, as the real one does.
    fn host_lists(&mut self, change: impl FnOnce(&mut Catalog)) {
        self.computer.update(|ws, cx| {
            let mut catalog = ws.catalog().clone();
            change(&mut catalog);
            ws.apply(HostUpdate::catalog(catalog), cx);
        });
        self.computer.cx.run_until_parked();
        self.refresh_computer_views();
    }

    fn quiesce(&mut self) {
        for idx in 0..PHONES {
            if self.wire.borrow().phones[idx].conn.is_none() {
                self.wire.borrow_mut().connect(idx);
                self.phones[idx].update(|ws, cx| {
                    ws.update_pairing(
                        PairingUpdate::Connected(computer_info()),
                        cx,
                    );
                });
                self.phones[idx].cx.run_until_parked();
            }
        }
        // First drain all pending `PluginCall`s so each phone receives its
        // sync `Called` BEFORE the async `PluginReply` fires for the SAME
        // call id (testing that `called_back` keeps the call id alive).
        for _ in 0..8 {
            let mut moved = false;
            for idx in 0..PHONES {
                while self.deliver_one_up(idx) {
                    moved = true;
                }
                while self.deliver_one_down(idx) {
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        while let Some((phone_idx, call_id, text)) =
            self.pending_async_replies.pop_front()
        {
            self.computer.update(|ws, cx| {
                ws.apply(
                    HostUpdate::PluginReply {
                        plugin: heiko_mcp::NAME.into(),
                        reply: serde_json::to_value(
                            heiko_mcp::ui::Reply::Prompt { text: text.clone() },
                        )
                        .unwrap(),
                        asker: Some(call_id),
                    },
                    cx,
                );
            });
            self.computer.cx.run_until_parked();
            // Deliver this async PluginReply to the asking phone and verify
            // its Called callback updated the composer before a later phone's
            // reply on the same shared collaborative draft overwrites it.
            while self.deliver_one_down(phone_idx) {}
            self.phones[phone_idx].cx.run_until_parked();
            let got = self.phones[phone_idx]
                .ws
                .read_with(&self.phones[phone_idx].cx, |ws, cx| {
                    ws.composer_text(cx).to_owned()
                });
            assert_eq!(
                got, text,
                "phone {phone_idx} dropped async PluginReply Called callback"
            );
            while self.deliver_one_up(phone_idx) {}
        }
        for _ in 0..24 {
            let mut moved = false;
            self.deliver_snapshots();
            self.refresh_computer_views();
            for idx in 0..PHONES {
                while self.deliver_one_down(idx) {
                    moved = true;
                }
                while self.deliver_one_views(idx) {
                    moved = true;
                }
                self.phones[idx].cx.run_until_parked();
                while self.deliver_one_up(idx) {
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
    }

    fn assert_full_parity(&mut self) {
        self.computer.read(assert_projects_hold);
        for phone in &self.phones {
            phone.read(assert_projects_hold);
        }
        let mut expected = self.computer.synced();
        expected.strip_for_phones();
        let host_run =
            self.computer.read(|ws| ws.run(&main_id()).unwrap().clone());

        for idx in 0..PHONES {
            let actual = self.phones[idx].synced();
            // 1. Exact Synced parity (including run.items, ToolCard marks,
            //    anchors, dropped, cut, plugin_states, ui_state, catalog).
            assert_eq!(
                actual.runs, expected.runs,
                "phone {idx} runs diverged from host"
            );
            assert_eq!(
                actual.ui_state, expected.ui_state,
                "phone {idx} ui_state diverged from host"
            );
            assert_eq!(
                actual.catalog, expected.catalog,
                "phone {idx} catalog diverged from host"
            );
            assert_eq!(
                actual.closed, expected.closed,
                "phone {idx} closed set diverged from host"
            );

            // 1b. Full BLAKE3 Merkle commitment parity (ADR 0072 Phase 4):
            //     Class A CRDT, Class B catalog/runs MerkleMaps, active
            //     device ViewCache MerkleMap, unified 5-domain RootDigest,
            //     and native BLAKE3 SequenceTree over every run's items.
            let device = format!("phone-{idx}");
            let host_merkle =
                self.computer.read(|ws| ws.class_b_merkle_for(&device));
            let phone_merkle = self.phones[idx].read(Workspace::class_b_merkle);
            assert_eq!(
                phone_merkle.runs.root(),
                host_merkle.runs.root(),
                "phone {idx} Class B runs BLAKE3 Merkle root diverged from host"
            );
            assert_eq!(
                phone_merkle.catalog.root(),
                host_merkle.catalog.root(),
                "phone {idx} Class B catalog BLAKE3 Merkle root diverged from host"
            );
            let host_device_views =
                self.computer.read(|ws| ws.phone_views_for(&device));
            let phone_views = self.phones[idx].read(Workspace::cached_views);
            let active_phone_views: BTreeMap<ViewKey, Built> = phone_views
                .iter()
                .filter(|(k, _)| host_device_views.contains_key(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let empty_ctx = heiko_crdt::dot::DotContext::new();
            let phone_scoped =
                heiko_ui_remote::class_b::ClassBMerkle::from_synced(
                    &actual,
                    &active_phone_views,
                );
            assert_eq!(
                phone_scoped
                    .root_digest(&actual.crdt, &empty_ctx)
                    .root_hash(),
                self.computer.read(|ws| ws.root_hash_for(&device)),
                "phone {idx} unified 5-domain BLAKE3 root_hash diverged from host"
            );
            if phone_views.len() == host_device_views.len() {
                assert_eq!(
                    self.phones[idx].read(Workspace::root_hash),
                    self.computer.read(|ws| ws.root_hash_for(&device)),
                    "phone {idx} direct root_hash() diverged from host"
                );
            }
            for (p_run, h_run) in actual.runs.iter().zip(&expected.runs) {
                assert_eq!(
                    p_run.items, h_run.items,
                    "phone {idx} RunView.items diverged for {}",
                    p_run.id.0
                );
            }

            // 2. Zero computer-only secret leak in serialized synced state.
            let dumped = heiko_crdt::canonical::encode_wire(&actual).unwrap();
            assert!(
                !dumped
                    .windows(SECRET_MARKER.len())
                    .any(|w| w == SECRET_MARKER.as_bytes()),
                "phone {idx} received computer-only secret: {actual:?}"
            );

            // 3. Every AtKey built from phone's run.items resolves on host
            //    to the EXACT SAME Built view as host's own run.items.
            let phone_run =
                self.phones[idx].read(|ws| ws.run(&main_id()).unwrap().clone());
            assert_eq!(
                phone_run.items.len(),
                host_run.items.len(),
                "phone {idx} run.items length shifted (AtKey indices broken)"
            );
            let layout = self.phones[idx].read(Workspace::view_layout);
            for (item_idx, (p_item, h_item)) in
                phone_run.items.iter().zip(&host_run.items).enumerate()
            {
                assert_eq!(
                    std::mem::discriminant(p_item),
                    std::mem::discriminant(h_item),
                    "phone {idx} item[{item_idx}] kind diverged"
                );
                match p_item {
                    Item::Anchor { key, .. } => {
                        let at = points::AtAnchor {
                            run: phone_run.info(),
                            key: key.clone(),
                            index: item_idx,
                        };
                        let key = ViewKey {
                            view: View::Point {
                                point: points::TRANSCRIPT.name.into(),
                                at: at.wire().unwrap(),
                            },
                            layout,
                        };
                        let built =
                            self.computer.read(|ws| ws.build_view(&key));
                        assert!(
                            !matches!(built, Built::Nothing),
                            "phone {idx} anchor AtKey[{item_idx}] resolved to Nothing"
                        );
                    }
                    Item::Rewrite {
                        key: Some(key),
                        tokens,
                        ..
                    } => {
                        let at = points::AtRewrite {
                            run: phone_run.info(),
                            key: key.clone(),
                            tokens: *tokens,
                            index: item_idx,
                        };
                        let key = ViewKey {
                            view: View::Point {
                                point: points::REWRITE.name.into(),
                                at: at.wire().unwrap(),
                            },
                            layout,
                        };
                        let built =
                            self.computer.read(|ws| ws.build_view(&key));
                        assert!(
                            !matches!(built, Built::Nothing),
                            "phone {idx} rewrite AtKey[{item_idx}] resolved to Nothing"
                        );
                    }
                    Item::Tool(card) => {
                        let at = heiko_ui_remote::views::at_card(
                            &phone_run,
                            card,
                            heiko_luau_plugins::NAME,
                        );
                        let host_at = heiko_ui_remote::views::at_card(
                            &host_run,
                            host_run.tool(&card.call_id).unwrap(),
                            heiko_luau_plugins::NAME,
                        );
                        for point in [
                            points::CARD.name,
                            points::CARD_BADGE.name,
                            points::CARD_BODY.name,
                            points::CARD_STAT.name,
                        ] {
                            let vk = ViewKey {
                                view: View::Point {
                                    point: point.into(),
                                    at: at.wire().unwrap(),
                                },
                                layout,
                            };
                            let host_vk = ViewKey {
                                view: View::Point {
                                    point: point.into(),
                                    at: host_at.wire().unwrap(),
                                },
                                layout,
                            };
                            assert_eq!(
                                self.computer.read(|ws| ws.build_view(&vk)),
                                self.computer
                                    .read(|ws| ws.build_view(&host_vk)),
                                "phone {idx} card {point} diverged"
                            );
                        }
                    }
                    _ => {}
                }
            }

            // 4. For any phone currently viewing MAIN, its drawn point
            //    views match what the computer builds in its layout.
            if self.phones[idx].read(|ws| ws.route() == &Route::Run(main_id()))
            {
                let at = AtRun {
                    run: phone_run.info(),
                };
                for name in [points::RUN_BANNER.name, points::PANE.name] {
                    // Draw once to populate ViewCache if not yet asked, then
                    // pump one round-trip.
                    let _ = if name == points::RUN_BANNER.name {
                        self.phones[idx].read(|ws| {
                            drawn(ws, points::RUN_BANNER, |_| Some(&at))
                        })
                    } else {
                        self.phones[idx]
                            .read(|ws| drawn(ws, points::PANE, |_| Some(&at)))
                    };
                    self.phones[idx].update(|ws, cx| ws.ask_for_views(cx));
                    while self.deliver_one_up(idx) {}
                    while self.deliver_one_views(idx) {}
                    let vk = ViewKey {
                        view: View::Point {
                            point: name.into(),
                            at: at.wire().unwrap(),
                        },
                        layout,
                    };
                    let want = self.computer.read(|ws| ws.build_view(&vk));
                    let got = if name == points::RUN_BANNER.name {
                        self.phones[idx].read(|ws| {
                            drawn(ws, points::RUN_BANNER, |_| Some(&at))
                        })
                    } else {
                        self.phones[idx]
                            .read(|ws| drawn(ws, points::PANE, |_| Some(&at)))
                    };
                    assert_eq!(
                        got, want,
                        "phone {idx} {name} diverged from host build_view"
                    );
                }
            }
        }
    }
}

#[hegel::state_machine]
impl HostPhoneParity {
    /// Streams a tool call start/end or text/turn-start on the main run.
    #[rule(weight = 4)]
    fn stream_run_event(&mut self, tc: TestCase) {
        self.seq += 1;
        let event = match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => {
                let id = format!("call-{}", self.seq);
                self.calls.push(id.clone());
                RunEvent::ToolStart {
                    run: main_id(),
                    call_id: id,
                    tool: "exec_command".into(),
                    args: json!({ "cmd": format!("echo {}", self.seq) }),
                    parent: None,
                }
            }
            1 if !self.calls.is_empty() => {
                let idx = tc.draw(
                    gs::integers::<usize>().max_value(self.calls.len() - 1),
                );
                let id = self.calls[idx].clone();
                RunEvent::ToolEnd {
                    run: main_id(),
                    call_id: id,
                    output: ToolOutput::text(format!("ok-{}", self.seq)).into(),
                    is_error: false,
                    parent: None,
                }
            }
            2 => RunEvent::TextDelta {
                run: main_id(),
                parent: None,
                delta: format!("word-{} ", self.seq),
            },
            _ => RunEvent::TurnStart {
                run: main_id(),
                turn: self.seq as u32,
            },
        };
        self.computer
            .update(|ws, cx| ws.apply(HostUpdate::Event(event), cx));
        self.refresh_computer_views();
    }

    /// Streams a live `RunEvent::PluginReport` or `HostUpdate::PluginFold`
    /// for `heiko-luau-plugins` exercising `RunCx::transcript` (`Item::Anchor`),
    /// `mark` (`Blocked`/`Flagged`), `dropped`, `cut`, `banner`, and `pane`.
    #[rule(weight = 5)]
    fn live_plugin_report(&mut self, tc: TestCase) {
        self.seq += 1;
        let mut view = serde_json::Map::new();
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 => {
                view.insert(
                    "note".into(),
                    json!({ "piece": "text", "text": format!("note-{}", self.seq) }),
                );
            }
            1 if !self.calls.is_empty() => {
                let idx = tc.draw(
                    gs::integers::<usize>().max_value(self.calls.len() - 1),
                );
                let call_id = self.calls[idx].clone();
                let mut entry = serde_json::Map::new();
                match tc.draw(gs::integers::<u8>().max_value(3)) {
                    0 => {
                        entry.insert("mark".into(), json!("blocked"));
                        entry.insert("reason".into(), json!("policy"));
                    }
                    1 => {
                        entry.insert("mark".into(), json!("flagged"));
                    }
                    2 => {
                        entry.insert("dropped".into(), json!("result"));
                    }
                    _ => {
                        entry.insert(
                            "cut".into(),
                            serde_json::to_value(OutputCut {
                                kept: 4,
                                lines: 40,
                                archive: "a.txt".into(),
                                tokens_before: 200,
                                tokens_after: 30,
                                cost: 0.0,
                            })
                            .unwrap(),
                        );
                    }
                }
                let mut calls = serde_json::Map::new();
                calls.insert(call_id, Value::Object(entry));
                view.insert("calls".into(), Value::Object(calls));
            }
            2 => {
                view.insert(
                    "banner".into(),
                    json!({
                        "piece": "row",
                        "children": [
                            { "piece": "text", "text": format!("b-{}", self.seq) },
                            { "piece": "button", "label": "Fill", "action": "heiko.composer",
                              "args": { "text": format!("cmd-{}", self.seq) }, "kind": "plain" }
                        ]
                    }),
                );
            }
            3 => {
                self.pane_fresh += 1;
                view.insert(
                    "pane".into(),
                    json!({
                        "title": "Plan",
                        "fresh": self.pane_fresh,
                        "body": { "piece": "text", "text": format!("p-{}", self.pane_fresh) }
                    }),
                );
            }
            _ => {
                let mut notes = serde_json::Map::new();
                notes.insert(
                    format!("k{}", self.seq % 3),
                    json!({ "piece": "text", "text": format!("kn-{}", self.seq) }),
                );
                view.insert("notes".into(), Value::Object(notes));
            }
        }
        let body = serde_json::to_value(heiko_luau_plugins::Record::View {
            plugin: "parity".into(),
            view: Value::Object(view),
        })
        .unwrap();
        self.luau_records.push(body.clone());
        let update = if tc.draw(gs::booleans()) {
            HostUpdate::Event(RunEvent::PluginReport {
                run: main_id(),
                plugin: heiko_luau_plugins::NAME.into(),
                body,
            })
        } else {
            HostUpdate::PluginFold {
                run: main_id(),
                plugin: heiko_luau_plugins::NAME.into(),
                body,
            }
        };
        self.computer.update(|ws, cx| ws.apply(update, cx));
        self.refresh_computer_views();
    }

    /// Context rewrite, plugin restate (without duplicating anchors), or
    /// spawning a `/goal` sub-agent whose placeholder title must reconcile
    /// on pluginless phones via `HostUpdate::Titled`.
    #[rule(weight = 2)]
    fn context_rewrite_restate_or_subagent(&mut self, tc: TestCase) {
        self.seq += 1;
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                let event = RunEvent::ContextRewritten {
                    run: main_id(),
                    plugin: heiko_luau_plugins::NAME.into(),
                    tokens_before: 1000 + self.seq,
                    tokens_after: 400,
                    trigger: Trigger::TurnEnd,
                };
                self.computer
                    .update(|ws, cx| ws.apply(HostUpdate::Event(event), cx));
            }
            1 if !self.luau_records.is_empty() => {
                let record = self.luau_records.last().unwrap().clone();
                self.computer.update(|ws, cx| {
                    ws.apply(
                        HostUpdate::PluginFold {
                            run: main_id(),
                            plugin: heiko_luau_plugins::NAME.into(),
                            body: record,
                        },
                        cx,
                    );
                });
            }
            _ => {
                let call_id = format!("spawn-{}", self.seq);
                let child_id = RunId(format!("sub-{}", self.seq).into());
                let start_call = RunEvent::ToolStart {
                    run: main_id(),
                    call_id: call_id.clone(),
                    tool: heiko_ui_plugin::vcs::SPAWN.into(),
                    args: json!({
                        "task": format!("/goal --continuations 2 ship {}", self.seq)
                    }),
                    parent: None,
                };
                let start_child = RunEvent::RunStart {
                    run: child_id,
                    parent: Some(main_id()),
                    agent: "coder".into(),
                    call: Some(call_id.into()),
                };
                self.computer.update(|ws, cx| {
                    ws.apply(HostUpdate::Event(start_call), cx);
                    ws.apply(HostUpdate::Event(start_child), cx);
                });
            }
        }
        self.refresh_computer_views();
    }

    /// Updates UI state and injects computer-only secrets into `Ui`,
    /// `Repo.repo.plugins`, and `Catalog.jobs`.
    #[rule(weight = 3)]
    fn ui_and_computer_only_secret(&mut self, tc: TestCase) {
        self.seq += 1;
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                let seq = self.seq;
                self.computer.update(|ws, cx| {
                    ws.apply(
                        HostUpdate::Ui(heiko_ui_plugin::UiEvent {
                            plugin: heiko_luau_plugins::NAME.into(),
                            key: "tab".into(),
                            value: Some(json!(seq)),
                        }),
                        cx,
                    );
                    ws.apply(
                        HostUpdate::Ui(heiko_ui_plugin::UiEvent {
                            plugin: "heiko-chatgpt".into(),
                            key: "token".into(),
                            value: Some(json!(SECRET_MARKER)),
                        }),
                        cx,
                    );
                });
            }
            1 => {
                // The repository where it is now, and its project.
                let (repo, mut project) = self.computer.read(|ws| {
                    let catalog = ws.catalog();
                    let repo = catalog.repo(REPO).expect("listed").clone();
                    let project = catalog.project(&repo.project).cloned();
                    (repo, project.expect("its project is listed"))
                });
                project.plugins.insert(
                    "heiko-chatgpt".into(),
                    PluginValue::from_json(json!({ "secret": SECRET_MARKER })),
                );
                self.computer.update(|ws, cx| {
                    ws.apply(
                        HostUpdate::Repo {
                            project,
                            repo: Box::new(repo),
                            main: None,
                        },
                        cx,
                    )
                });
            }
            _ => {
                let mut catalog = self.computer.read(|ws| ws.catalog().clone());
                catalog.jobs.push(heiko_ui_plugin::JobInfo {
                    plugin: "heiko-chatgpt".into(),
                    name: format!("j-{}", self.seq),
                    label: SECRET_MARKER.into(),
                    fraction: 0.5,
                    line: SECRET_MARKER.into(),
                    page: None,
                    stopping: false,
                });
                self.computer.update(|ws, cx| {
                    ws.apply(HostUpdate::catalog(catalog), cx)
                });
            }
        }
        self.refresh_computer_views();
    }

    /// The person hides a project, gives one another name, or removes a
    /// repository from one: on the computer, or on a phone, connected or
    /// not, whose request the host takes when it arrives.
    #[rule(weight = 3)]
    fn person_changes_a_project(&mut self, tc: TestCase) {
        self.seq += 1;
        let phone = tc
            .draw(gs::weighted_booleans(0.6))
            .then(|| tc.draw(gs::integers::<usize>().max_value(PHONES - 1)));
        let catalog = match phone {
            Some(idx) => self.phones[idx].read(|ws| ws.catalog().clone()),
            None => self.computer.read(|ws| ws.catalog().clone()),
        };
        let name = format!("named {}", self.seq);
        // What the device does, and what the host makes of the
        // computer's own request.
        type Change = Box<dyn Fn(&mut Catalog)>;
        type Act = Box<dyn FnOnce(&mut Workspace, &mut Context<Workspace>)>;
        let (act, host): (Act, Change) = match tc
            .draw(gs::integers::<u8>().max_value(2))
        {
            0 => {
                // Another project stays listed, as the sidebar asks.
                tc.assume(catalog.listed_projects().count() > 1);
                let id = projects::pick_listed(&tc, &catalog, None).unwrap();
                tc.event("a project is hidden");
                let hidden = id.clone();
                (
                    Box::new(move |ws, cx| ws.remove_project(&id, cx)),
                    Box::new(move |catalog| {
                        projects::host::hide(catalog, &hidden)
                    }),
                )
            }
            1 => {
                let Some(id) = projects::pick_listed(&tc, &catalog, None)
                else {
                    tc.reject()
                };
                let (renamed, to) = (id.clone(), name.clone());
                (
                    Box::new(move |ws, cx| ws.rename_project(&id, &name, cx)),
                    Box::new(move |catalog| {
                        projects::host::rename(catalog, &renamed, &to)
                    }),
                )
            }
            _ => {
                let Some(repo) = projects::pick_repo(&tc, &catalog) else {
                    tc.reject()
                };
                tc.event("a repository is removed");
                let removed = repo.clone();
                (
                    Box::new(move |ws, cx| ws.remove_repo(&repo, cx)),
                    Box::new(move |catalog| {
                        projects::host::remove_repo(catalog, &removed);
                    }),
                )
            }
        };
        match phone {
            Some(idx) => {
                self.phones[idx].update(act);
                self.phones[idx].cx.run_until_parked();
            }
            None => {
                self.computer.update(act);
                self.computer.cx.run_until_parked();
                self.host_lists(host);
            }
        }
    }

    /// The host lists a new repository in a project, moves a repository
    /// to another project, or starts a run in one of them: each a new
    /// catalog, or a run that names where it is.
    #[rule(weight = 3)]
    fn host_changes_projects(&mut self, tc: TestCase) {
        self.seq += 1;
        let seq = self.seq;
        let mut catalog = self.computer.read(|ws| ws.catalog().clone());
        let projects: Vec<heiko_ui_plugin::ProjectId> =
            catalog.projects.iter().map(|p| p.id.clone()).collect();
        let to = tc.draw(gs::sampled_from(projects).print_as_debug());
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                tc.event("the host adds a repository");
                let name = format!("added-{seq}");
                let (repo, main) =
                    projects::host::add_repo(&mut catalog, &to, &name);
                let project = catalog.project(&to).unwrap().clone();
                self.computer.update(|ws, cx| {
                    ws.apply(
                        HostUpdate::Repo {
                            project,
                            repo: Box::new(repo),
                            main: Some(Box::new(main)),
                        },
                        cx,
                    );
                });
            }
            1 => {
                let Some(repo) = projects::pick_repo(&tc, &catalog) else {
                    tc.reject()
                };
                if projects::host::move_repo(&mut catalog, &repo, &to) {
                    tc.event("the host moves a repository");
                }
                self.computer.update(|ws, cx| {
                    ws.apply(HostUpdate::catalog(catalog), cx)
                });
            }
            _ => {
                let repos = catalog.repos_of(&to);
                tc.assume(!repos.is_empty());
                let n =
                    tc.draw(gs::integers::<usize>().max_value(repos.len() - 1));
                let run = projects::run_in(
                    &format!("started-{seq}"),
                    &format!("started {seq}"),
                    to.as_str(),
                    &repos[n].name,
                );
                self.computer.update(|ws, cx| {
                    ws.apply(HostUpdate::Run(Box::new(run)), cx)
                });
            }
        }
        self.computer.cx.run_until_parked();
        self.refresh_computer_views();
    }

    /// A phone navigates among Home, MAIN, and FORK, and renders.
    #[rule(weight = 4)]
    fn phone_navigate_and_draw(&mut self, tc: TestCase) {
        let idx = tc.draw(gs::integers::<usize>().max_value(PHONES - 1));
        let target = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Route::inbox(),
            1 => Route::Run(main_id()),
            _ if self.fork_alive => Route::Run(fork_id()),
            _ => Route::Run(main_id()),
        };
        self.phones[idx].update(|ws, cx| ws.navigate(target, cx));
        self.phones[idx].cx.run_until_parked();
    }

    /// Resizes and zooms a phone across `PHONE_MAX` / `NARROW_MAX`.
    #[rule(weight = 3)]
    fn phone_resize_and_zoom(&mut self, tc: TestCase) {
        let idx = tc.draw(gs::integers::<usize>().max_value(PHONES - 1));
        let width = tc.draw(gs::sampled_from(vec![390., 700., 800., 1150.]));
        let delta = tc.draw(gs::integers::<i32>().min_value(-2).max_value(2));
        self.phones[idx].width = width;
        self.phones[idx]
            .cx
            .simulate_resize(size(px(width), px(844.)));
        self.phones[idx].update(|ws, cx| ws.zoom_by(delta, cx));
        self.phones[idx].cx.run_until_parked();
    }

    /// Sends a phone `PluginCall` whose `on_action` emits a sync `Called`,
    /// plus queues an async `PluginReply { asker: Some(id) }` for the same
    /// call id so multi-step callback retention is exercised.
    #[rule(weight = 2)]
    fn phone_multi_step_call(&mut self, tc: TestCase) {
        let idx = tc.draw(gs::integers::<usize>().max_value(PHONES - 1));
        self.seq += 1;
        let sync_text = format!("sync-{}", self.seq);
        let expected_after = format!("reply-{}", self.seq);
        let origin = CallOrigin {
            run: Some(main_id()),
            params: BTreeMap::new(),
        };
        let before_up = self.wire.borrow().phones[idx].up.len();
        self.phones[idx].update(|ws, cx| {
            ws.plugin_action(
                heiko_luau_plugins::NAME,
                "heiko.composer",
                &json!({ "text": sync_text }),
                &origin,
                cx,
            );
        });
        self.phones[idx].cx.run_until_parked();
        let call_id = {
            let w = self.wire.borrow();
            w.phones[idx].up.iter().skip(before_up).find_map(|up| {
                let body = up.body();
                let Some(PhoneUp::Event(WorkspaceEvent::PluginCall {
                    id, ..
                })) = mirror::from_phone(body.as_slice().to_vec())
                else {
                    return None;
                };
                Some(id)
            })
        };
        if let Some(id) = call_id {
            self.pending_async_replies
                .push_back((idx, id, expected_after));
        }
    }

    /// Drops `FORK` on the computer (verifying non-hijack on phones on Home
    /// and non-echo of `CloseRun`), or simulates `PreparePullRequest`
    /// failure while a phone is on `Route::PullRequest`.
    #[rule(weight = 2)]
    fn host_drop_or_pr_fail(&mut self, tc: TestCase) {
        if self.fork_alive && tc.draw(gs::booleans()) {
            self.fork_alive = false;
            self.computer.update(|ws, cx| {
                ws.apply(
                    HostUpdate::Dropped {
                        run: fork_id(),
                        result: Ok(()),
                    },
                    cx,
                );
            });
        } else {
            let idx = tc.draw(gs::integers::<usize>().max_value(PHONES - 1));
            self.phones[idx].update(|ws, cx| {
                ws.navigate(Route::PullRequest(main_id()), cx)
            });
            self.pr_open_on = Some(idx);
            let comp_route_before = self.computer.read(|ws| ws.route().clone());
            self.computer.update(|ws, cx| {
                ws.apply(
                    HostUpdate::PullRequestState {
                        run: main_id(),
                        state: PrState::Failed("no forge".into()),
                    },
                    cx,
                );
            });
            assert_eq!(
                self.computer.read(|ws| ws.route().clone()),
                comp_route_before,
                "PreparePullRequest failure hijacked desktop route"
            );
        }
    }

    /// Disconnects or reconnects a phone (losing transient `Views` on
    /// disconnect; reconnecting triggers `ask_views_again()` + replay or
    /// `Snapshot` if the feed rolled past 24 messages).
    #[rule(weight = 3)]
    fn toggle_connection(&mut self, tc: TestCase) {
        let idx = tc.draw(gs::integers::<usize>().max_value(PHONES - 1));
        let connected = self.wire.borrow().phones[idx].conn.is_some();
        if connected {
            self.wire.borrow_mut().disconnect(idx);
            let device = format!("phone-{idx}");
            self.computer.update(|ws, _| ws.forget_phone(&device));
        } else {
            self.wire.borrow_mut().connect(idx);
            self.phones[idx].update(|ws, cx| {
                ws.update_pairing(
                    PairingUpdate::Connected(computer_info()),
                    cx,
                );
            });
            self.phones[idx].cx.run_until_parked();
        }
    }

    /// Delivers one queued down, views, or up message on a chosen phone.
    #[rule(weight = 5)]
    fn step_network(&mut self, tc: TestCase) {
        let idx = tc.draw(gs::integers::<usize>().max_value(PHONES - 1));
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                self.deliver_one_down(idx);
            }
            1 => {
                self.deliver_one_views(idx);
            }
            _ => {
                self.deliver_one_up(idx);
            }
        }
    }

    /// Reconnects every phone, drains all queues & frames, and asserts
    /// full host-vs-phone structural, `AtKey`, and view parity.
    #[rule(weight = 2)]
    fn quiesce_and_assert_parity(&mut self, _tc: TestCase) {
        self.quiesce();
        self.assert_full_parity();
        if let Some(idx) = self.pr_open_on.take() {
            assert_ne!(
                self.phones[idx].read(|ws| ws.route().clone()),
                Route::PullRequest(main_id()),
                "phone {idx} stuck on PullRequest loading screen after failure"
            );
        }
    }

    /// Every step, on every device, whatever has arrived: every
    /// repository is in exactly one project, a project's runs are those
    /// of its repositories, and what is hidden is History's alone.
    #[invariant(always_run)]
    fn projects_hold_on_every_device(&self, _tc: TestCase) {
        self.computer
            .read(|ws| assert_one_project_each(ws.catalog()));
        self.computer.read(assert_projects_hold);
        for phone in &self.phones {
            phone.read(assert_projects_hold);
        }
    }

    /// Every step: phones must never echo host broadcasts (`CloseRun` /
    /// `PreviewLanding`), never hold computer-only secrets, and keep
    /// `compact()`/`screen_width()` consistent with zoom.
    #[invariant(always_run)]
    fn no_echo_no_secret_and_layout_consistent(&self, _tc: TestCase) {
        let w = self.wire.borrow();
        for (idx, pwire) in w.phones.iter().enumerate() {
            assert!(
                pwire.echoed_host_events.is_empty(),
                "phone {idx} echoed host broadcasts back up: {:?}",
                pwire.echoed_host_events
            );
            let synced = self.phones[idx].synced();
            let dumped = heiko_crdt::canonical::encode_wire(&synced).unwrap();
            assert!(
                !dumped
                    .windows(SECRET_MARKER.len())
                    .any(|w| w == SECRET_MARKER.as_bytes()),
                "phone {idx} leaked computer-only secret mid-flight"
            );
            self.phones[idx].read(|ws| {
                if ws.compact() {
                    assert_eq!(
                        ws.screen_width(),
                        px(self.phones[idx].width),
                        "phone {idx} compact screen_width mismatch"
                    );
                }
            });
        }
    }
}

#[hegel::test(
    test_cases = 60,
    suppress_health_check = [HealthCheck::TooSlow]
)]
fn host_and_pluginless_phones_stay_in_parity(tc: TestCase) {
    let world = projects::world(&tc, 3, 2);
    hegel::stateful::machine(HostPhoneParity::in_world(Some(world)))
        .steps(35)
        .run(tc);
}

/// The case the model found: the host lists the computer's project
/// again (a `Repo` update, its project not hidden), and a phone hides
/// that project before the update reaches it. Only the computer shows a
/// project the host lists again, as a change phones join: the phone
/// keeps its hiding, which the host takes after, and every device ends
/// the same.
#[test]
fn a_phone_s_hiding_outlives_an_older_listing_from_the_host() {
    let other = Repo::new("other", "");
    let world = World {
        catalog: Catalog {
            projects: vec![heiko_ui_remote::catalog::Project::new(
                "other",
                "other",
                [other.id.clone()],
            )],
            repos: vec![other],
            ..Default::default()
        },
        runs: Vec::new(),
    };
    let mut m = HostPhoneParity::in_world(Some(world));
    let (repo, project) = m.computer.read(|ws| {
        let catalog = ws.catalog();
        let repo = catalog.repo(REPO).expect("listed").clone();
        let project = catalog.project(&repo.project).cloned();
        (repo, project.expect("its project is listed"))
    });
    let id = project.id.clone();
    m.computer.update(|ws, cx| {
        ws.apply(
            HostUpdate::Repo {
                project,
                repo: Box::new(repo),
                main: None,
            },
            cx,
        )
    });
    m.refresh_computer_views();
    m.phones[0].update(|ws, cx| ws.remove_project(&id, cx));
    m.phones[0].cx.run_until_parked();
    m.quiesce();
    m.assert_full_parity();
    assert!(m.computer.read(|ws| !ws.catalog().is_listed_project(&id)));
}

#[ignore]
#[hegel::test(
    test_cases = 100,
    suppress_health_check = [HealthCheck::TooSlow]
)]
fn host_and_pluginless_phones_stay_in_parity_deep(tc: TestCase) {
    let world = projects::world(&tc, 3, 2);
    hegel::stateful::machine(HostPhoneParity::in_world(Some(world)))
        .steps(60)
        .run(tc);
}

/// Interactive BLAKE3 Merkle reconciliation (`MerkleProbe` / `MerkleReply` /
/// `MerkleFetch` / `MerklePut`) converges a phone after an offline gap without
/// sending a full `Snapshot`, fetching strictly the changed runs and matching
/// `phone.root_hash() == host.root_hash_for("phone-0")` bit-for-bit.
#[test]
fn incremental_merkle_sync_converges_host_and_phone_root_hashes() {
    use heiko_crdt::{
        merkle::NibblePrefix,
        sync::{Domain, reconcile_merkle_reply},
    };

    let mut parity = HostPhoneParity::new();
    // Add several extra runs so we can prove unchanged runs are NOT fetched.
    for n in 0..8 {
        let id = RunId(format!("stable-run-{n}").into());
        let mut run = RunView::new(id, format!("Run {n}"), "coder", "gpt-6")
            .in_repo(REPO);
        run.items.push(Item::Text(format!("initial-{n}")));
        parity.computer.update(|ws, cx| {
            ws.apply(HostUpdate::Run(Box::new(run)), cx);
        });
    }
    parity.quiesce();
    parity.assert_full_parity();

    // Disconnect phone 0 so it misses all subsequent host updates.
    parity.wire.borrow_mut().disconnect(0);
    // Mutate only `stable-run-3` on the host (leaving the other 7 untouched).
    let edited_id = RunId("stable-run-3".into());
    parity.computer.update(|ws, cx| {
        ws.apply(
            HostUpdate::Event(RunEvent::TextDelta {
                run: edited_id.clone(),
                parent: None,
                delta: " updated-while-away".into(),
            }),
            cx,
        );
    });
    parity.computer.cx.run_until_parked();

    // Reconcile phone 0 purely via interactive BLAKE3 Merkle sync (no Snapshot).
    let host_merkle =
        parity.computer.read(|ws| ws.class_b_merkle_for("phone-0"));
    let mut phone_merkle = parity.phones[0].read(Workspace::class_b_merkle);
    let mut fetched_run_keys = std::collections::BTreeSet::new();

    for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
        let mut probes = vec![NibblePrefix::root()];
        while !probes.is_empty() {
            // Round-trip probe & reply through the real PhoneUp / HostUpdate wire.
            let probe_wire = remote::to_computer(&PhoneUp::MerkleProbe {
                domain,
                prefixes: probes,
            })
            .unwrap();
            let Some(PhoneUp::MerkleProbe {
                domain: d,
                prefixes,
            }) = mirror::from_phone(probe_wire.into_vec())
            else {
                panic!("MerkleProbe failed wire round-trip");
            };
            let answers = host_merkle.answer_probe(d, &prefixes);
            let reply_wire = mirror::to_phones(&HostUpdate::MerkleReply {
                domain: d,
                answers,
            })
            .unwrap();
            let HostUpdate::MerkleReply { domain: d, answers } =
                heiko_crdt::canonical::decode(&reply_wire).unwrap()
            else {
                panic!("MerkleReply failed wire round-trip");
            };

            let step =
                reconcile_merkle_reply(phone_merkle.map_mut(d), &answers);
            if !step.fetch_keys.is_empty() {
                if d == Domain::Runs {
                    fetched_run_keys.extend(step.fetch_keys.iter().cloned());
                }
                let fetch_wire = remote::to_computer(&PhoneUp::MerkleFetch {
                    domain: d,
                    keys: step.fetch_keys,
                })
                .unwrap();
                let Some(PhoneUp::MerkleFetch { domain: d, keys }) =
                    mirror::from_phone(fetch_wire.into_vec())
                else {
                    panic!("MerkleFetch failed wire round-trip");
                };
                let (entries, deleted) = host_merkle.answer_fetch(d, &keys);
                let put_wire = mirror::to_phones(&HostUpdate::MerklePut {
                    domain: d,
                    entries,
                    deleted,
                })
                .unwrap();
                let HostUpdate::MerklePut {
                    domain: d,
                    entries,
                    deleted,
                } = heiko_crdt::canonical::decode(&put_wire).unwrap()
                else {
                    panic!("MerklePut failed wire round-trip");
                };
                phone_merkle.apply_put(d, entries, &deleted);
            }
            probes = step.next_probes;
        }
    }

    parity.phones[0].update(|ws, cx| {
        ws.apply_merkle_state(&phone_merkle, cx).unwrap();
    });
    parity.phones[0].cx.run_until_parked();

    // Only the single edited run was transferred over the wire!
    assert_eq!(
        fetched_run_keys,
        [edited_id.0.as_bytes().to_vec()].into_iter().collect(),
        "Merkle sync fetched unchanged runs"
    );
    // Exact 5-domain BLAKE3 root hash & item convergence!
    assert_eq!(
        parity.phones[0].read(Workspace::root_hash),
        parity.computer.read(|ws| ws.root_hash_for("phone-0")),
        "phone root_hash must equal host root_hash_for after Merkle sync"
    );
    let phone_run =
        parity.phones[0].read(|ws| ws.run(&edited_id).unwrap().clone());
    let host_run = parity
        .computer
        .read(|ws| ws.run(&edited_id).unwrap().clone());
    assert_eq!(phone_run.items, host_run.items);
}

/// Offline phone cold-start from `replica.cbor` + persisted `ViewCache` +
/// content-addressed BLAKE3 `BlobCache` renders runs, views, and verified
/// pictures in airplane mode with zero network requests and identical root hash.
#[test]
fn offline_phone_cold_start_restores_replica_views_and_blake3_blobs() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use heiko_ai::message::ImageContent;
    use heiko_ui_remote::{
        blobs::{BLOBS_DIR, BlobCache},
        class_b::PersistedReplica,
        view::Picture,
    };

    let mut parity = HostPhoneParity::new();
    // Navigate phone 0 to MAIN so its ViewCache populates ADR 0046 views.
    parity.phones[0].update(|ws, cx| ws.navigate(Route::Run(main_id()), cx));
    parity.quiesce();
    parity.assert_full_parity();

    // Persist phone 0's offline replica (`replica.cbor`) and a BLAKE3 image blob.
    let dir = tempfile::tempdir().unwrap();
    let blob_dir = dir.path().join(BLOBS_DIR);
    let cache = BlobCache::open(&blob_dir);
    let raw_png =
        vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    let img = ImageContent {
        mime_type: "image/png".into(),
        data: STANDARD.encode(&raw_png),
    };
    let pic = Picture::of(&img);
    assert!(cache.put_verified(&pic.key, &raw_png).unwrap());
    let replica_id =
        parity.phones[0].read(|ws| ws.persisted_class_a().hlc.replica());
    let persisted = parity.phones[0].read(Workspace::persisted_replica);
    persisted.store(dir.path()).unwrap();
    let expected_views = persisted.views.clone();
    let expected_root = parity.computer.read(|ws| ws.root_hash_for("phone-0"));

    // Cold-start a brand-new phone Workspace in a fresh app context completely
    // offline (airplane mode).
    let mut app_cx = TestAppContext::single();
    app_cx.update(heiko_ui_remote::init);
    let window = app_cx.add_window(|window, cx| {
        Workspace::new("cold-phone", Vec::new(), Catalog::default(), window, cx)
    });
    let cold_ws = window.root(&mut app_cx).unwrap();
    let mut cold_cx = VisualTestContext::from_window(window.into(), &app_cx);
    let pic_requests = Rc::new(RefCell::new(0usize));
    let pic_counter = pic_requests.clone();
    let loaded = PersistedReplica::load(dir.path(), replica_id).unwrap();
    let reopened_blobs = BlobCache::open(&blob_dir);
    cold_cx.update(|_, cx| {
        cx.subscribe(&cold_ws, move |_, event: &WorkspaceEvent, _| {
            if matches!(event, WorkspaceEvent::Picture { .. }) {
                *pic_counter.borrow_mut() += 1;
            }
        })
        .detach();
        cold_ws.update(cx, |ws, cx| {
            ws.draw_remote_views();
            ws.set_blob_cache(reopened_blobs);
            ws.restore_replica(loaded, cx);
        });
    });
    cold_cx.run_until_parked();

    // Immediately offline: identical BLAKE3 root hash, runs, views, and blob hit!
    cold_ws.read_with(&cold_cx, |ws, _| {
        assert_eq!(ws.cached_views(), expected_views);
        assert_eq!(ws.root_hash(), expected_root);
        assert!(ws.has_picture(&pic.key));
    });
    assert_eq!(
        *pic_requests.borrow(),
        0,
        "cached BLAKE3 blob must render offline with zero network requests"
    );
}
