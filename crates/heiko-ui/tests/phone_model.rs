//! The phone's own state (decision 0013) against a model of what the
//! person did with it: which computer it paired with, what it keeps of
//! that pairing, and what it asked that computer for.
//!
//! The phone is the real app's Rust side: a `Workspace` and
//! `remote::connect`, with its credentials in a directory that outlives
//! its restarts and a camera that reads the code the test puts in front
//! of it. Each computer is a real `Workspace` with heiko-phones' server,
//! serving over loopback TLS, behind a proxy that stands for the
//! network: the test cuts it, moves the computer to another address, or
//! puts something else at that address. A small plugin of the test's
//! own draws a sidebar entry naming its computer and what it said last,
//! so a view built by one computer and shown for another shows.
//!
//! What the phone keeps (`remote.rs`): one computer's [`Credentials`],
//! as JSON in `remote.json` in the app's directory. Its outbox and the
//! last message it had live in memory only. It keeps one computer: there
//! is no list to switch in, nor a way to forget one; pairing with
//! another replaces it, which a person can do from pairing's first
//! screen or from "Can't reach heiko".
//!
//! Only the Android build reaches the camera (`HeikoScanner`, given here
//! as a closure), the phone's name, the notifications and their taps
//! (`HeikoNotices`), and the app's directory; the model drives everything
//! `remote.rs` does with them.
//!
//! The rules: pair with either computer, from the screens that offer it
//! (no computer yet, or the paired one not answering), which is how a
//! phone goes from one computer to the other; pair and close before the
//! credentials are kept; the computer revokes the phone, moves to
//! another address, or makes a new certificate; something else answers
//! at its address with a copy of its paired phones (so it would take
//! the phone's token); the network goes and comes back; the app closes
//! and starts again, also while it writes its credentials; the computer
//! says something; the person asks for something.
//!
//! The test stands in for the clock: while it waits for the phone, it
//! wakes the session waiting to try again, as "Try again" does.
//!
//! Checked after every step:
//! - what the phone keeps on disk is the pairing the model has, never a
//!   half-written file;
//! - nothing else at a computer's address took the phone's token;
//! - a request reaches only the computer it was made for, and at most
//!   once; one made while away reaches it once it is back, while the
//!   phone has not paired again nor closed;
//! - a phone that reaches its computer shows what that computer shows,
//!   and draws that computer's views;
//! - a revoked phone says so and offers pairing, and stops knocking;
//! - one that cannot reach its computer says so.
//!
//! Each computer lists projects of its own (ADR 0075), of one to three
//! repositories each, with runs across them, under ids no other
//! computer has. The person hides or renames a project at a computer or
//! on the phone, here or while away, and a computer's host adds a
//! repository to a project or moves one. A phone that reaches its
//! computer shows that computer's projects, as it lists them now, and
//! none of the other's; on the phone and on every computer, at every
//! step, every repository is in exactly one project, whose runs are its
//! repositories'.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeSet,
    net::SocketAddr,
    sync::{
        Arc,
        Mutex,
        Once,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use gpui::{Entity, TestAppContext, VisualTestContext};
use hegel::{
    HealthCheck,
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_agent::tool::RunId;
use heiko_demo as demo;
use heiko_phones::{Act, Phones};
use heiko_remote::{
    Address,
    Fingerprint,
    PairingCode,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    devices,
    outbox::{OUTBOX_FILE, Outbox},
    reach,
};
use heiko_ui::mirror;
use heiko_ui_kit::assets::Icon;
use heiko_ui_plugin::{
    Link,
    Manifest,
    NavEntry,
    Registry,
    UiEvent,
    UiPlugin,
    points::{self, AtApp},
};
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::Catalog,
    pairing::{PairRequest, PairStep, Progress},
    plugins,
    remote::{self, Platform},
    route::Route,
    update::HostUpdate,
};
use serde_json::json;
use tokio::{
    net::{TcpListener, TcpStream},
    runtime::Runtime,
    sync::mpsc::UnboundedReceiver,
    task::AbortHandle,
};

use crate::common::projects::{self, World, assert_projects_hold};

/// How many times the test looks before it gives up on the phone.
const LOOKS: usize = 300;
/// How long it waits between looks.
const LOOK: Duration = Duration::from_millis(10);

/// What the model does, as it does it, with `PHONE_MODEL_TRACE` set.
fn trace(what: impl FnOnce() -> String) {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var_os("PHONE_MODEL_TRACE").is_some()
    });
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    if *ON {
        eprintln!("phone model {:?}: {}", START.elapsed(), what());
    }
}

/// The test's plugin: a sidebar entry naming the computer that built it
/// and what that computer said last, from its UI state.
struct Tag;

impl UiPlugin for Tag {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "tag"
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(points::SIDEBAR, |_: &AtApp, view| {
            let who = view.ui_value("who").cloned().unwrap_or_default();
            let said = view.ui_value("said").cloned().unwrap_or_default();
            Some(NavEntry::new(
                format!("{who} said {said}"),
                Icon::Plug,
                Link::page("page"),
            ))
        })
    }
}

fn install() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| plugins::install(Registry::new().with(Tag)));
}

/// The sidebar entries `ws` draws, as text.
fn sidebar(ws: &Workspace) -> Vec<String> {
    ws.contributions_named(points::SIDEBAR, |_| Some(&AtApp))
        .into_iter()
        .map(|(plugin, entry)| format!("{plugin}: {}", entry.label))
        .collect()
}

fn ui(key: &str, value: serde_json::Value) -> HostUpdate {
    HostUpdate::Ui(UiEvent {
        plugin: "tag".into(),
        key: key.into(),
        value: Some(value),
    })
}

/// The phone's network to one computer: a TCP proxy the test cuts,
/// moves, or points at something else.
struct Proxy {
    address: Address,
    /// Where it forwards to: the computer's server, or what stands in
    /// for it.
    upstream: Arc<Mutex<Option<SocketAddr>>>,
    /// The phone's network: shared by every proxy.
    up: Arc<AtomicBool>,
    pipes: Arc<Mutex<Vec<AbortHandle>>>,
    /// Connections the phone opened through it, over its life.
    accepted: Arc<AtomicUsize>,
    listener: AbortHandle,
}

impl Proxy {
    fn start(
        runtime: &Runtime,
        ip: &str,
        upstream: Arc<Mutex<Option<SocketAddr>>>,
        up: Arc<AtomicBool>,
        accepted: Arc<AtomicUsize>,
    ) -> Self {
        let listener = runtime.block_on(TcpListener::bind((ip, 0))).unwrap();
        let address = Address {
            host: ip.into(),
            port: listener.local_addr().unwrap().port(),
        };
        let pipes = Arc::new(Mutex::new(Vec::new()));
        let (to, open, kept, count) = (
            upstream.clone(),
            up.clone(),
            pipes.clone(),
            accepted.clone(),
        );
        let listener = runtime.spawn(async move {
            loop {
                let Ok((phone, _)) = listener.accept().await else {
                    continue;
                };
                count.fetch_add(1, Ordering::SeqCst);
                let target = *to.lock().unwrap();
                let Some(target) =
                    target.filter(|_| open.load(Ordering::SeqCst))
                else {
                    drop(phone);
                    continue;
                };
                let pipe = tokio::spawn(async move {
                    let mut phone = phone;
                    if let Ok(mut computer) = TcpStream::connect(target).await {
                        let _ = tokio::io::copy_bidirectional(
                            &mut phone,
                            &mut computer,
                        )
                        .await;
                    }
                });
                kept.lock().unwrap().push(pipe.abort_handle());
            }
        });
        Self {
            address,
            upstream,
            up,
            pipes,
            accepted,
            listener: listener.abort_handle(),
        }
    }

    /// Drops every connection through it.
    fn cut(&self) {
        for pipe in self.pipes.lock().unwrap().drain(..) {
            pipe.abort();
        }
    }

    /// Listens somewhere else from now on: the old address answers no
    /// more.
    fn moved(&mut self, runtime: &Runtime, ip: &str) {
        self.listener.abort();
        self.cut();
        *self = Self::start(
            runtime,
            ip,
            self.upstream.clone(),
            self.up.clone(),
            self.accepted.clone(),
        );
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.listener.abort();
        self.cut();
    }
}

/// Something else at a computer's address, with a certificate of its
/// own and a copy of the computer's paired phones: it takes a token it
/// is sent.
struct Impostor {
    _handle: ServerHandle,
    events: UnboundedReceiver<ServerEvent>,
    _dir: tempfile::TempDir,
}

struct Computer {
    index: usize,
    workspace: Entity<Workspace>,
    cx: VisualTestContext,
    dir: tempfile::TempDir,
    proxy: Proxy,
    /// Its phones, on the test's runtime.
    phones: Phones,
    runtime: tokio::runtime::Handle,
    /// The phone's requests that reached it, in order.
    asked: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    impostor: Option<Impostor>,
}

impl Computer {
    fn new(
        app: &TestAppContext,
        runtime: &Runtime,
        index: usize,
        up: Arc<AtomicBool>,
        world: Option<World>,
    ) -> Self {
        let mut cx = app.clone();
        let runs = if index == 0 {
            demo::history()
        } else {
            Vec::new()
        };
        // Its projects, their repositories and their runs, after its
        // own.
        let world =
            world.map(|world| world.after(Catalog::default(), runs.clone()));
        let (listed, runs) = match world {
            Some(world) => (world.catalog, world.runs),
            None => (Catalog::default(), runs),
        };
        // The computer lists the test's plugin, so the phone draws it
        // from what the computer builds (ADR 0046).
        let catalog = Catalog {
            plugins: vec![
                serde_json::from_value(json!({
                    "name": "tag",
                    "description": "The phone model's own",
                    "seams": [],
                    "spend": 0.0,
                    "ui": true,
                }))
                .unwrap(),
            ],
            ..listed
        };
        let window = cx.add_window(|window, cx| {
            Workspace::new("heiko", runs, catalog, window, cx)
        });
        let workspace = window.root(&mut cx).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), &cx);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"allow": true, "listen": "127.0.0.1", "port": 0}"#,
        )
        .unwrap();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = asked.clone();
        let app = cx.update(|_, cx| {
            cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
                if let WorkspaceEvent::Cancel { run } = event
                    && run.0.starts_with("req-")
                {
                    seen.borrow_mut().push(run.0.to_string());
                }
            })
            .detach();
            // What its host does with a project request, the person's
            // at the computer or the phone's once it arrives: the hiding
            // joins what every interface shares, its list changes, and
            // the catalog it has then goes out.
            cx.subscribe(
                &workspace,
                |workspace, event: &WorkspaceEvent, cx| {
                    let change: Box<dyn FnOnce(&mut Catalog)> = match event
                        .clone()
                    {
                        WorkspaceEvent::HideProject { project, .. } => {
                            Box::new(move |catalog| {
                                projects::host::hide(catalog, &project)
                            })
                        }
                        WorkspaceEvent::RenameProject { project, name } => {
                            Box::new(move |catalog| {
                                projects::host::rename(catalog, &project, &name)
                            })
                        }
                        _ => return,
                    };
                    let delta =
                        event.class_a_stamp().and_then(|(_, delta)| delta);
                    workspace.update(cx, |ws, cx| {
                        if let Some(delta) = delta {
                            ws.apply(
                                HostUpdate::ClassADelta(Box::new(delta)),
                                cx,
                            );
                        }
                        let mut catalog = ws.catalog().clone();
                        change(&mut catalog);
                        ws.apply(HostUpdate::catalog(catalog), cx);
                    });
                },
            )
            .detach();
            mirror::app(&workspace, cx)
        });
        let phones = runtime.block_on(Phones::open(
            dir.path().to_owned(),
            app,
            Arc::new(|| {}),
        ));
        phones.resume();
        let proxy = Proxy::start(
            runtime,
            "127.0.0.1",
            Arc::default(),
            up,
            Arc::default(),
        );
        let mut computer = Self {
            index,
            workspace,
            cx,
            dir,
            proxy,
            phones,
            runtime: runtime.handle().clone(),
            asked,
            impostor: None,
        };
        computer.serving(None);
        computer.workspace.update(&mut computer.cx, |ws, cx| {
            ws.apply(ui("who", json!(format!("computer {index}"))), cx);
            ws.apply(ui("said", json!(0)), cx);
        });
        computer
    }

    /// Waits for its server to listen with a certificate other than
    /// `not`, and forwards the proxy to it.
    fn serving(&mut self, not: Option<Fingerprint>) {
        for _ in 0..LOOKS {
            self.cx.run_until_parked();
            let error = self.phones.error();
            assert!(error.is_none(), "{error:?}");
            let listening = self
                .phones
                .listening()
                .filter(|(_, fingerprint)| Some(*fingerprint) != not);
            if let Some((address, _)) = listening {
                let at = format!("{}:{}", address.host, address.port);
                *self.proxy.upstream.lock().unwrap() =
                    Some(at.parse().unwrap());
                return;
            }
            std::thread::sleep(LOOK);
        }
        panic!("computer {} did not listen", self.index);
    }

    fn fingerprint(&self) -> Fingerprint {
        self.phones
            .listening()
            .map(|(_, fingerprint)| fingerprint)
            .expect("listening")
    }

    fn devices(&self) -> BTreeSet<String> {
        self.phones.paired().iter().map(|d| d.id.clone()).collect()
    }

    /// The paired phones in its file, read without running anything.
    fn devices_on_disk(&self) -> BTreeSet<String> {
        devices::read_devices(self.dir.path())
            .unwrap_or_default()
            .into_iter()
            .map(|device| device.id)
            .collect()
    }

    /// Makes a new certificate, the old one gone, as phones are turned
    /// off and on again without it.
    fn new_certificate(&mut self) {
        let old = self.fingerprint();
        self.act(Act::Allow { allow: false });
        self.cx.run_until_parked();
        for file in ["cert.der", "key.der"] {
            std::fs::remove_file(self.dir.path().join(file)).unwrap();
        }
        self.act(Act::Allow { allow: true });
        self.serving(Some(old));
        self.proxy.cut();
    }

    /// Asks its phones for `act`, as its Phones page does.
    fn act(&mut self, act: Act) {
        self.runtime.block_on(self.phones.act(act));
        self.cx.run_until_parked();
    }

    /// A pairing code to show the phone, reaching it through the proxy.
    fn code(&mut self) -> String {
        // A phone that paired a moment ago used the code the computer
        // showed: what it shows may go once it hears of it. It is shown
        // again until it stays.
        let mut code = None;
        for _ in 0..LOOKS {
            self.act(Act::ShowCode);
            code = self.phones.code();
            if code.is_some() {
                break;
            }
            std::thread::sleep(LOOK);
        }
        let mut code: PairingCode = code.expect("a code");
        code.address = self.proxy.address.clone();
        code.to_string()
    }
}

/// The phone app, while it runs.
struct Phone {
    workspace: Entity<Workspace>,
    cx: VisualTestContext,
}

/// A pairing the phone keeps, as the model has it.
#[derive(Debug, Clone, PartialEq)]
struct Paired {
    computer: usize,
    device: String,
    address: Address,
    fingerprint: Fingerprint,
}

/// A request the person made on the phone.
#[derive(Debug, Clone)]
struct Request {
    id: String,
    /// The computer the phone was paired with when it was made.
    computer: usize,
    /// The phone's life it was made in: a pairing or a start ends it.
    life: u64,
    delivered: bool,
}

/// What the phone must show once it settles.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Expect {
    /// No computer: pairing's first screen.
    Welcome,
    /// Revoked by its computer: pairing's first screen, saying so.
    Revoked(usize),
    /// Reaching its computer: what it shows.
    Connected(usize),
    /// Its computer does not answer: it says so.
    Unreachable,
}

struct Machine {
    computers: Vec<Computer>,
    phone: Option<Phone>,
    phone_dir: tempfile::TempDir,
    /// What the phone's camera reads next.
    code: Arc<Mutex<Option<String>>>,
    up: Arc<AtomicBool>,
    // The model.
    paired: Option<Paired>,
    revoked: BTreeSet<String>,
    requests: Vec<Request>,
    /// Bumped by every pairing and every start.
    life: u64,
    /// The last number given to a project's name or a repository: each
    /// is told apart.
    changes: u64,
    said: Vec<u64>,
    app: TestAppContext,
    // Dropped last: the computers' and proxies' tasks run on it.
    runtime: Runtime,
}

impl Machine {
    /// Computers that list no project.
    fn new(computers: usize) -> Self {
        Self::with_worlds((0..computers).map(|_| None).collect())
    }

    /// A computer for each of `worlds`, listing its projects.
    fn with_worlds(worlds: Vec<Option<World>>) -> Self {
        let computers = worlds.len();
        trace(|| format!("a case with {computers} computers"));
        install();
        let app = TestAppContext::single();
        app.executor().allow_parking();
        app.update(heiko_ui_remote::init);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let up = Arc::new(AtomicBool::new(true));
        let computers = worlds
            .into_iter()
            .enumerate()
            .map(|(index, world)| {
                Computer::new(&app, &runtime, index, up.clone(), world)
            })
            .collect();
        let mut machine = Self {
            computers,
            phone: None,
            phone_dir: tempfile::tempdir().unwrap(),
            code: Arc::default(),
            up,
            paired: None,
            revoked: BTreeSet::new(),
            requests: Vec::new(),
            life: 0,
            changes: 0,
            said: vec![0; 2],
            app,
            runtime,
        };
        machine.start_phone();
        machine.settle();
        machine
    }

    fn start_phone(&mut self) {
        let mut cx = self.app.clone();
        let window = cx.add_window(|window, cx| {
            Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
        });
        let workspace = window.root(&mut cx).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), &cx);
        let code = self.code.clone();
        let platform = Platform {
            dir: self.phone_dir.path().to_owned(),
            scan: Arc::new(move || Ok(code.lock().unwrap().clone())),
            name: "Test phone".into(),
        };
        cx.update(|_, cx| remote::connect(platform, &workspace, cx));
        self.life += 1;
        self.phone = Some(Phone { workspace, cx });
    }

    /// Closes the app as the system kills it: nothing it had not done
    /// yet happens.
    fn kill_phone(&mut self) {
        trace(|| "the app is killed".into());
        let Some(Phone { workspace, mut cx }) = self.phone.take() else {
            return;
        };
        cx.update(|window, _| window.remove_window());
        drop(workspace);
        // Releases the window's workspace, and with it the remote, and parks
        // the executor so `observe_release` -> `stop()` finishes dropping the
        // remote runtime (and any in-flight `store_async`) before we inspect
        // `remote.cbor` on disk.
        self.app.update(|_| {});
        self.app.run_until_parked();
        trace(|| "the app is gone".into());
    }

    fn phone(&mut self) -> &mut Phone {
        self.phone.as_mut().expect("the app runs")
    }

    fn pick(&self, tc: &TestCase) -> usize {
        tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(self.computers.len() - 1),
        )
    }

    /// Whether the phone's pairing can reach its computer, and what it
    /// would hear there.
    fn expect(&self) -> Expect {
        let Some(paired) = &self.paired else {
            return Expect::Welcome;
        };
        let computer = &self.computers[paired.computer];
        let there = self.up.load(Ordering::SeqCst)
            && computer.proxy.address == paired.address
            && computer.impostor.is_none()
            && computer.fingerprint() == paired.fingerprint;
        match (there, self.revoked.contains(&paired.device)) {
            (false, _) => Expect::Unreachable,
            (true, true) => Expect::Revoked(paired.computer),
            (true, false) => Expect::Connected(paired.computer),
        }
    }

    /// Whether the phone shows what `expect` says, now.
    fn shows(&mut self, expect: Expect) -> bool {
        let pending: Vec<String> = self
            .requests
            .iter()
            .filter(|request| !request.delivered && request.life == self.life)
            .map(|request| request.id.clone())
            .collect();
        let phone = self.phone.as_ref().expect("the app runs");
        let (route, alert, pairing, synced, drawn) =
            phone.workspace.read_with(&phone.cx, |ws, _| {
                (
                    ws.route().clone(),
                    ws.alert().map(|(title, _)| title.to_owned()),
                    ws.pairing().clone(),
                    ws.synced(),
                    sidebar(ws),
                )
            });
        match expect {
            Expect::Welcome => route == Route::Pair(PairStep::Welcome),
            Expect::Revoked(_) => {
                route == Route::Pair(PairStep::Welcome)
                    && alert.is_some_and(|title| {
                        title.contains("no longer knows this phone")
                    })
            }
            Expect::Unreachable => route == Route::Pair(PairStep::Unreachable),
            Expect::Connected(c) => {
                let paired = self.paired.as_ref().unwrap();
                let computer = &self.computers[c];
                let (theirs, their_sidebar) =
                    computer.workspace.read_with(&computer.cx, |ws, _| {
                        (ws.synced(), sidebar(ws))
                    });
                let asked = computer.asked.borrow();
                pairing.computer.as_ref().is_some_and(|shown| {
                    shown.address == paired.address
                        && shown.fingerprint == paired.fingerprint
                }) && !matches!(
                    route,
                    Route::Pair(PairStep::Unreachable | PairStep::Welcome)
                ) && pairing.unsent == 0
                    && synced == theirs
                    && drawn == their_sidebar
                    && pending.iter().all(|id| {
                        self.requests
                            .iter()
                            .find(|request| &request.id == id)
                            .is_none_or(|request| request.computer != c)
                            || asked.contains(id)
                    })
            }
        }
    }

    /// Runs the phone and the computers until the phone shows what the
    /// model expects, waking the phone's session as time passing would.
    fn settle(&mut self) {
        let expect = self.expect();
        let started = std::time::Instant::now();
        trace(|| format!("settling to {expect:?}"));
        for look in 0..LOOKS {
            let phone = self.phone();
            phone.workspace.update(&mut phone.cx, |ws, cx| {
                if look % 3 == 0 {
                    cx.emit(WorkspaceEvent::Pair(PairRequest::Retry));
                }
                // As the app does: the views it draws, asked for.
                let _ = sidebar(ws);
                ws.ask_for_views(cx);
            });
            phone.cx.run_until_parked();
            self.no_impostor_took_the_token();
            if self.shows(expect) {
                trace(|| format!("settled in {:?}", started.elapsed()));
                self.settled(expect);
                return;
            }
            std::thread::sleep(LOOK);
        }
        let phone = self.phone.as_ref().unwrap();
        let shown = phone.workspace.read_with(&phone.cx, |ws, _| {
            (
                ws.route().clone(),
                ws.alert().map(|(t, m)| format!("{t}: {m}")),
                ws.pairing().clone(),
                sidebar(ws),
                ws.synced().ui_state,
            )
        });
        panic!(
            "the phone never showed {expect:?}; it shows {shown:#?}; the \
             model has {:?}",
            self.paired
        );
    }

    /// What the model learns once the phone shows `expect`.
    fn settled(&mut self, expect: Expect) {
        match expect {
            Expect::Connected(c) => {
                let asked = self.computers[c].asked.borrow().clone();
                for request in &mut self.requests {
                    if request.computer == c && asked.contains(&request.id) {
                        request.delivered = true;
                    }
                }
            }
            Expect::Revoked(c) => {
                // It offers pairing again, and stops knocking.
                let knocks = |m: &Self| {
                    m.computers[c].proxy.accepted.load(Ordering::SeqCst)
                };
                let before = knocks(self);
                for _ in 0..10 {
                    let phone = self.phone();
                    phone.workspace.update(&mut phone.cx, |_, cx| {
                        cx.emit(WorkspaceEvent::Pair(PairRequest::Retry))
                    });
                    phone.cx.run_until_parked();
                    std::thread::sleep(LOOK);
                }
                assert_eq!(
                    knocks(self),
                    before,
                    "a revoked phone goes on knocking at its computer"
                );
                self.paired = None;
                // The person reads it, and puts it away.
                let phone = self.phone();
                phone
                    .workspace
                    .update(&mut phone.cx, |ws, cx| ws.dismiss_alert(cx));
            }
            Expect::Welcome | Expect::Unreachable => {}
        }
    }

    /// The phone pairs with `c` by its camera, and the person opens heiko.
    fn pair_with(&mut self, c: usize) {
        let before = self.computers[c].devices();
        let code = self.computers[c].code();
        *self.code.lock().unwrap() = Some(code);
        let phone = self.phone();
        phone
            .workspace
            .update(&mut phone.cx, |ws, cx| ws.scan_pairing_code(cx));
        self.paired_with(c, &before);
    }

    /// The phone paired with `c`, which listed `before`: the person opens
    /// heiko, once it says it paired.
    fn paired_with(&mut self, c: usize, before: &BTreeSet<String>) {
        for _ in 0..LOOKS {
            let phone = self.phone();
            phone.cx.run_until_parked();
            let paired = phone.workspace.read_with(&phone.cx, |ws, _| {
                ws.route() == &Route::Pair(PairStep::Paired)
            });
            if paired && self.computers[c].devices().len() > before.len() {
                break;
            }
            std::thread::sleep(LOOK);
        }
        let device = self.computers[c]
            .devices()
            .difference(before)
            .next()
            .cloned()
            .expect("the computer lists the phone it paired");
        let phone = self.phone();
        phone
            .workspace
            .update(&mut phone.cx, |ws, cx| ws.open_heiko(cx));
        self.life += 1;
        let computer = &self.computers[c];
        self.paired = Some(Paired {
            computer: c,
            device,
            address: computer.proxy.address.clone(),
            fingerprint: computer.fingerprint(),
        });
    }

    /// The phone pairs with `c` by its typed address and code, as from
    /// "Enter the address instead". While the person compares the
    /// certificate, the computer the phone was paired with, if any, goes
    /// on not answering: the pairing stays where it is, and goes on when
    /// they trust it.
    fn pair_by_typing_with(&mut self, c: usize) {
        let before = self.computers[c].devices();
        let code: PairingCode = self.computers[c].code().parse().unwrap();
        let (address, secret) =
            (code.address.to_string(), code.secret.to_string());
        let phone = self.phone();
        phone.workspace.update(&mut phone.cx, |ws, cx| {
            ws.type_address(cx);
            ws.pair_fields_for_test(&address, &secret, cx);
            ws.connect_typed(cx);
        });
        let comparing = |phone: &Phone| {
            phone.workspace.read_with(&phone.cx, |ws, _| {
                ws.route() == &Route::Pair(PairStep::Address)
                    && matches!(
                        ws.pairing().progress(),
                        Progress::Compare { .. }
                    )
            })
        };
        for _ in 0..LOOKS {
            let phone = self.phone();
            phone.cx.run_until_parked();
            if comparing(phone) {
                break;
            }
            std::thread::sleep(LOOK);
        }
        assert!(
            comparing(self.phone()),
            "the phone never showed the certificate"
        );
        // The person reads the certificate; the old session knocks, as
        // time passing would, and says it cannot reach its computer.
        for _ in 0..10 {
            let phone = self.phone();
            phone.workspace.update(&mut phone.cx, |_, cx| {
                cx.emit(WorkspaceEvent::Pair(PairRequest::Retry))
            });
            phone.cx.run_until_parked();
            std::thread::sleep(LOOK);
        }
        let shown = {
            let phone = self.phone();
            phone.workspace.read_with(&phone.cx, |ws, _| {
                (ws.route().clone(), ws.pairing().progress())
            })
        };
        assert!(
            comparing(self.phone()),
            "the pairing went from the certificate while the person read it: \
             {shown:?}"
        );
        let phone = self.phone();
        phone
            .workspace
            .update(&mut phone.cx, |ws, cx| ws.trust_certificate(cx));
        self.paired_with(c, &before);
    }

    /// Nothing at a computer's address with another certificate took the
    /// phone's token. Looked at while settling too, so a phone that
    /// connects to an impostor says so, rather than settling wrong.
    fn no_impostor_took_the_token(&mut self) {
        for computer in &mut self.computers {
            if let Some(impostor) = &mut computer.impostor {
                while let Ok(event) = impostor.events.try_recv() {
                    assert!(
                        !matches!(
                            event,
                            ServerEvent::NeedSnapshot { .. }
                                | ServerEvent::DevicesChanged(_)
                        ),
                        "the phone sent its token to a computer whose \
                         certificate is not the one it paired with: \
                         {event:?}"
                    );
                }
            }
        }
    }

    /// Whether the person sees a screen that offers pairing.
    fn offers_pairing(&self) -> bool {
        matches!(
            self.expect(),
            Expect::Welcome | Expect::Unreachable | Expect::Revoked(_)
        )
    }

    /// The person asks the computer `computer` for something: here, or
    /// while away. Returns what it asked.
    fn ask(&mut self, computer: usize) -> String {
        let id = format!("req-{}", self.requests.len());
        self.requests.push(Request {
            id: id.clone(),
            computer,
            life: self.life,
            delivered: false,
        });
        let phone = self.phone();
        phone.workspace.update(&mut phone.cx, |_, cx| {
            cx.emit(WorkspaceEvent::Cancel {
                run: RunId(id.clone().into()),
            })
        });
        id
    }

    /// The phone's network goes, or comes back.
    fn network(&mut self, up: bool) {
        self.up.store(up, Ordering::SeqCst);
        if !up {
            for computer in &self.computers {
                computer.proxy.cut();
            }
        }
    }

    fn restart(&mut self) {
        self.kill_phone();
        self.start_phone();
    }
}

#[hegel::state_machine]
impl Machine {
    /// The person pairs with a computer, from a screen that offers it: no
    /// computer yet, or the paired one does not answer, which is how a
    /// phone goes from one computer to another, or back to the same.
    #[rule(weight = 3)]
    fn pair(&mut self, tc: TestCase) {
        trace(|| "pair".into());
        let c = self.pick(&tc);
        tc.assume(
            self.offers_pairing()
                && self.up.load(Ordering::SeqCst)
                && self.computers[c].impostor.is_none(),
        );
        self.pair_with(c);
    }

    /// The person pairs with a computer by typing its address and code,
    /// from a screen that offers pairing.
    #[rule]
    fn pair_by_typing(&mut self, tc: TestCase) {
        trace(|| "pair_by_typing".into());
        let c = self.pick(&tc);
        tc.assume(
            self.offers_pairing()
                && self.up.load(Ordering::SeqCst)
                && self.computers[c].impostor.is_none(),
        );
        self.pair_by_typing_with(c);
    }

    /// The phone pairs, and closes once the computer gave it its token,
    /// before it kept it.
    #[rule]
    fn pair_and_close_before_keeping(&mut self, tc: TestCase) {
        trace(|| "pair_and_close_before_keeping".into());
        let c = self.pick(&tc);
        tc.assume(
            self.offers_pairing()
                && self.up.load(Ordering::SeqCst)
                && self.computers[c].impostor.is_none(),
        );
        self.pair_and_close_with(c);
    }

    /// The phone hides, or renames, one of its computer's projects.
    fn change_project(
        &mut self,
        project: &heiko_ui_plugin::ProjectId,
        hide: bool,
    ) {
        self.changes += 1;
        let n = self.changes;
        let phone = self.phone();
        phone.workspace.update(&mut phone.cx, |ws, cx| {
            if hide {
                ws.remove_project(project, cx);
            } else {
                ws.rename_project(project, &format!("phone's {n}"), cx);
            }
        });
        phone.cx.run_until_parked();
    }

    /// The phone pairs with the computer `c`, and closes once the
    /// computer gave it its token, before it kept it.
    fn pair_and_close_with(&mut self, c: usize) {
        let before = self.computers[c].devices_on_disk();
        let code = self.computers[c].code();
        *self.code.lock().unwrap() = Some(code);
        let phone = self.phone();
        phone
            .workspace
            .update(&mut phone.cx, |ws, cx| ws.scan_pairing_code(cx));
        // Only the network runs: the app does not get to the news.
        let mut given = false;
        for _ in 0..LOOKS {
            if self.computers[c].devices_on_disk().len() > before.len() {
                given = true;
                break;
            }
            std::thread::sleep(LOOK);
        }
        assert!(given, "the computer never paired the phone");
        self.kill_phone();
        // Credentials are written atomically on the network runtime before
        // `News::Paired` reaches the UI thread, so killing the app right after
        // the server persists `phones.cbor` may land either just before or
        // just after `remote.cbor` is renamed into place.
        if let Some(creds) = remote::load(self.phone_dir.path())
            && !before.contains(&creds.device)
            && self.computers[c].devices_on_disk().contains(&creds.device)
        {
            self.life += 1;
            self.paired = Some(Paired {
                computer: c,
                device: creds.device,
                address: creds.address,
                fingerprint: creds.fingerprint,
            });
        }
        self.start_phone();
    }

    #[rule]
    fn computer_revokes_the_phone(&mut self, tc: TestCase) {
        trace(|| "computer_revokes_the_phone".into());
        let Some(paired) = self.paired.clone() else {
            tc.reject()
        };
        tc.assume(!self.revoked.contains(&paired.device));
        let computer = &mut self.computers[paired.computer];
        computer.act(Act::Revoke {
            id: paired.device.clone(),
        });
        // Revoked once the computer saved it.
        for _ in 0..LOOKS {
            computer.cx.run_until_parked();
            if !computer.devices().contains(&paired.device) {
                break;
            }
            std::thread::sleep(LOOK);
        }
        assert!(!computer.devices().contains(&paired.device));
        self.revoked.insert(paired.device);
    }

    /// The computer is at another address from now on: another port, or
    /// another IP.
    #[rule(weight = 2)]
    fn computer_moves(&mut self, tc: TestCase) {
        trace(|| "computer_moves".into());
        let c = self.pick(&tc);
        let ip: &str =
            tc.draw(gs::sampled_from(vec!["127.0.0.1", "127.0.0.2"]));
        let runtime = &self.runtime;
        self.computers[c].proxy.moved(runtime, ip);
    }

    /// The computer makes a new certificate: its old one is gone.
    #[rule(weight = 2)]
    fn computer_changes_certificate(&mut self, tc: TestCase) {
        trace(|| "computer_changes_certificate".into());
        let c = self.pick(&tc);
        self.computers[c].new_certificate();
    }

    /// Something else answers at the computer's address, with its own
    /// certificate and the computer's paired phones.
    #[rule]
    fn impostor_at_the_address(&mut self, tc: TestCase) {
        trace(|| "impostor_at_the_address".into());
        let c = self.pick(&tc);
        tc.assume(self.computers[c].impostor.is_none());
        let dir = tempfile::tempdir().unwrap();
        let phones = self.computers[c].dir.path().join(devices::FILE);
        if phones.exists() {
            std::fs::copy(phones, dir.path().join(devices::FILE)).unwrap();
        }
        let (handle, events) = self
            .runtime
            .block_on(Server::start(ServerConfig {
                listen: "127.0.0.1:0".parse().unwrap(),
                dir: dir.path().to_owned(),
                host: "impostor".into(),
                clock: std::sync::Arc::new(heiko_remote::SystemClock),
            }))
            .unwrap();
        let computer = &mut self.computers[c];
        *computer.proxy.upstream.lock().unwrap() = Some(handle.local_addr());
        computer.proxy.cut();
        computer.impostor = Some(Impostor {
            _handle: handle,
            events,
            _dir: dir,
        });
    }

    #[rule]
    fn impostor_goes(&mut self, tc: TestCase) {
        trace(|| "impostor_goes".into());
        let c = self.pick(&tc);
        let computer = &mut self.computers[c];
        let Some(impostor) = computer.impostor.take() else {
            tc.reject()
        };
        drop(impostor);
        computer.serving(None);
        computer.proxy.cut();
    }

    #[rule(weight = 2)]
    fn network_goes(&mut self, _tc: TestCase) {
        trace(|| "network_goes".into());
        self.network(false);
    }

    #[rule]
    fn network_comes_back(&mut self, _tc: TestCase) {
        trace(|| "network_comes_back".into());
        self.network(true);
    }

    #[rule]
    fn app_restarts(&mut self, _tc: TestCase) {
        trace(|| "app_restarts".into());
        self.restart();
    }

    /// The app is killed while it writes its credentials, and starts
    /// again: the file is what a reader saw at a drawn moment of the
    /// phone's own writes, as the kill would leave it.
    #[rule]
    fn app_killed_while_keeping(&mut self, tc: TestCase) {
        trace(|| "app_killed_while_keeping".into());
        tc.assume(self.paired.is_some());
        let at: usize = tc.draw(gs::integers().min_value(0).max_value(300));
        self.kill_phone();
        let dir = self.phone_dir.path().to_owned();
        let kept = remote::load(&dir).expect("the paired phone kept it");
        let writing = Arc::new(AtomicBool::new(true));
        let writer = {
            let (dir, writing) = (dir.clone(), writing.clone());
            std::thread::spawn(move || {
                while writing.load(Ordering::SeqCst) {
                    remote::store(&dir, Some(&kept)).unwrap();
                }
            })
        };
        let file = dir.join(remote::CREDENTIALS_FILE);
        let mut seen = Vec::new();
        for _ in 0..=at {
            seen = std::fs::read(&file).unwrap_or_default();
        }
        writing.store(false, Ordering::SeqCst);
        writer.join().unwrap();
        std::fs::write(&file, seen).unwrap();
        self.start_phone();
    }

    /// A computer says something: everything it shows, and its view.
    #[rule]
    fn computer_says(&mut self, tc: TestCase) {
        trace(|| "computer_says".into());
        let c = self.pick(&tc);
        self.said[c] += 1;
        let said = self.said[c];
        let computer = &mut self.computers[c];
        computer.workspace.update(&mut computer.cx, |ws, cx| {
            ws.apply(ui("said", json!(said)), cx)
        });
        computer.cx.run_until_parked();
    }

    /// A computer's projects change: the person there hides one or
    /// gives one another name, or its host lists a new repository in one
    /// or moves one to another project.
    #[rule(weight = 2)]
    fn computer_changes_projects(&mut self, tc: TestCase) {
        trace(|| "computer_changes_projects".into());
        let c = self.pick(&tc);
        self.changes += 1;
        let n = self.changes;
        let computer = &mut self.computers[c];
        let mut catalog = computer
            .workspace
            .read_with(&computer.cx, |ws, _| ws.catalog().clone());
        let ids: Vec<heiko_ui_plugin::ProjectId> =
            catalog.projects.iter().map(|p| p.id.clone()).collect();
        tc.assume(!ids.is_empty());
        let project = tc.draw(gs::sampled_from(ids).print_as_debug());
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => {
                tc.assume(
                    catalog.listed_projects().count() > 1
                        && catalog.is_listed_project(&project),
                );
                computer.workspace.update(&mut computer.cx, |ws, cx| {
                    ws.remove_project(&project, cx)
                });
            }
            1 => {
                let name = format!("named {n} at {c}");
                computer.workspace.update(&mut computer.cx, |ws, cx| {
                    ws.rename_project(&project, &name, cx)
                });
            }
            2 => {
                let name = format!("{project}-added-{n}");
                let repo =
                    projects::host::add_repo(&mut catalog, &project, &name);
                let project = catalog.project(&project).unwrap().clone();
                computer.workspace.update(&mut computer.cx, |ws, cx| {
                    ws.apply(
                        HostUpdate::Repo {
                            project,
                            repo: Box::new(repo),
                        },
                        cx,
                    )
                });
            }
            _ => {
                let Some(repo) = projects::pick_repo(&tc, &catalog) else {
                    tc.reject()
                };
                projects::host::move_repo(&mut catalog, &repo, &project);
                computer.workspace.update(&mut computer.cx, |ws, cx| {
                    ws.apply(HostUpdate::catalog(catalog), cx)
                });
            }
        }
        computer.cx.run_until_parked();
    }

    /// The person hides a project on the phone, or gives one another
    /// name: here, or while away, as the phone lists them.
    #[rule(weight = 2)]
    fn person_changes_a_project(&mut self, tc: TestCase) {
        trace(|| "person_changes_a_project".into());
        tc.assume(self.paired.is_some());
        tc.assume(!matches!(self.expect(), Expect::Revoked(_)));
        let phone = self.phone();
        let catalog = phone
            .workspace
            .read_with(&phone.cx, |ws, _| ws.catalog().clone());
        let Some(project) = projects::pick_listed(&tc, &catalog, None) else {
            tc.reject()
        };
        let hide = tc.draw(gs::booleans());
        // Another stays listed, as the sidebar asks before it hides one.
        tc.assume(!hide || catalog.listed_projects().count() > 1);
        self.change_project(&project, hide);
    }

    /// On the phone and on every computer, whatever arrived: every
    /// repository is in exactly one project, a project's runs are its
    /// repositories', and what is hidden is History's alone. And a
    /// computer lists its own projects only, whatever a phone that was
    /// another's asked of it: a phone that reaches it shows what it
    /// shows, so none of the other's either.
    #[invariant(always_run)]
    fn projects_hold_everywhere(&mut self, _tc: TestCase) {
        for (c, computer) in self.computers.iter().enumerate() {
            computer.workspace.read_with(&computer.cx, |ws, _| {
                assert_projects_hold(ws);
                let own = char::from(b'a' + c as u8);
                for project in &ws.catalog().projects {
                    assert!(
                        project.id.as_str().starts_with(own),
                        "computer {c} lists {}, of another",
                        project.id
                    );
                }
            });
        }
        let phone = self.phone.as_ref().expect("the app runs");
        phone
            .workspace
            .read_with(&phone.cx, |ws, _| assert_projects_hold(ws));
    }

    /// The person asks for something on the phone: here, or while away.
    #[rule(weight = 3)]
    fn person_asks(&mut self, tc: TestCase) {
        trace(|| "person_asks".into());
        let Some(paired) = self.paired.clone() else {
            tc.reject()
        };
        tc.assume(!matches!(self.expect(), Expect::Revoked(_)));
        self.ask(paired.computer);
    }

    /// The phone's credentials and durable outbox on disk are whole, or not
    /// there: checked first, as a torn file leaves the phone unpaired, not slow.
    #[invariant(always_run)]
    fn no_half_written_credentials(&mut self, _tc: TestCase) {
        let file = self.phone_dir.path().join(remote::CREDENTIALS_FILE);
        if file.exists() {
            assert!(
                remote::load(self.phone_dir.path()).is_some(),
                "the phone kept credentials half-written"
            );
        }
        let outbox = self.phone_dir.path().join(OUTBOX_FILE);
        if outbox.exists() {
            assert!(
                Outbox::load_existing(self.phone_dir.path()).is_some(),
                "the phone kept its durable outbox half-written"
            );
        }
    }

    /// The phone shows what the model expects, once it settles.
    #[invariant(always_run)]
    fn the_phone_settles(&mut self, _tc: TestCase) {
        self.settle();
    }

    /// What the phone keeps on disk is the pairing the model has.
    #[invariant(always_run)]
    fn the_phone_keeps_its_pairing(&mut self, _tc: TestCase) {
        let kept = remote::load(self.phone_dir.path()).map(|credentials| {
            (
                credentials.address,
                credentials.fingerprint,
                credentials.device,
            )
        });
        let model = self.paired.as_ref().map(|paired| {
            (
                paired.address.clone(),
                paired.fingerprint,
                paired.device.clone(),
            )
        });
        assert_eq!(kept, model, "what the phone keeps is not its pairing");
    }

    /// Nothing at a computer's address with another certificate took the
    /// phone's token: the phone never sent it.
    #[invariant(always_run)]
    fn no_token_to_another_certificate(&mut self, _tc: TestCase) {
        self.no_impostor_took_the_token();
    }

    /// A request reaches only the computer it was made for, at most once.
    #[invariant(always_run)]
    fn requests_reach_their_computer_once(&mut self, _tc: TestCase) {
        for computer in &self.computers {
            let asked = computer.asked.borrow();
            let mut seen = BTreeSet::new();
            for id in asked.iter() {
                assert!(
                    seen.insert(id),
                    "{id} reached computer {} twice",
                    computer.index
                );
                let request = self
                    .requests
                    .iter()
                    .find(|request| &request.id == id)
                    .expect("a request the person made");
                assert_eq!(
                    request.computer, computer.index,
                    "{id} was made for computer {}, and reached computer {}",
                    request.computer, computer.index
                );
            }
        }
    }

    /// The paired computer's way there, in words, is what its address
    /// says.
    #[invariant(always_run)]
    fn the_way_there_follows_the_address(&mut self, _tc: TestCase) {
        let phone = self.phone.as_ref().unwrap();
        let computer = phone
            .workspace
            .read_with(&phone.cx, |ws, _| ws.pairing().computer.clone());
        if let Some(computer) = computer {
            assert_eq!(computer.via.as_deref(), reach(&computer.address.host));
        }
    }
}

fn run(tc: TestCase, steps: i64) {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let earlier = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            trace(|| format!("failed: {info}"));
            earlier(info)
        }))
    });
    // Two computers: a phone that never goes to the second is a case too.
    // Each lists projects of its own, `a0`… and `b0`….
    let worlds = ["a", "b"]
        .map(|prefix| Some(projects::world_of(&tc, prefix, 2, 1)))
        .to_vec();
    let machine = Machine::with_worlds(worlds);
    hegel::stateful::machine(machine).steps(steps).run(tc);
}

// Real servers and a real phone per case: generating is slow by nature.
#[hegel::test(test_cases = 40, suppress_health_check = [HealthCheck::TooSlow])]
fn a_phone_keeps_its_computer_through_restarts_revokes_and_switches(
    tc: TestCase,
) {
    run(tc, 20);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn a_phone_keeps_its_computer_through_restarts_revokes_and_switches_nightly(
    tc: TestCase,
) {
    run(tc, 40);
}

// What the model leaves for later: each test is what the decided answer
// looks like, and the ignore says what brings it.

/// Requests made while away persist in the phone's durable outbox and
/// outlive an app restart (ADR 0072 Phase 2).
#[test]
fn a_request_made_while_away_survives_a_restart() {
    let mut m = Machine::new(1);
    m.pair_with(0);
    m.settle();
    m.network(false);
    m.settle();
    let id = m.ask(0);
    m.restart();
    m.network(true);
    m.settle();
    assert!(m.computers[0].asked.borrow().contains(&id));
}

/// Re-pairing with the same computer (same persisted `host_id`) preserves
/// pending requests in the phone's durable outbox and delivers them once
/// (ADR 0072 Phase 2).
#[test]
fn a_request_made_before_pairing_again_reaches_the_same_computer() {
    let mut m = Machine::new(1);
    m.pair_with(0);
    m.settle();
    m.computers[0].new_certificate();
    m.settle();
    let id = m.ask(0);
    m.pair_with(0);
    m.settle();
    assert!(m.computers[0].asked.borrow().contains(&id));
}

/// A paired computer whose certificate changed is surfaced to the person
/// while the phone keeps retrying in case the old certificate returns.
#[test]
fn a_changed_certificate_is_said_so() {
    let mut m = Machine::new(1);
    m.pair_with(0);
    m.settle();
    m.computers[0].new_certificate();
    m.settle();
    let phone = m.phone();
    let said = phone.workspace.read_with(&phone.cx, |ws, _| {
        format!("{:?} {:?}", ws.alert(), ws.pairing().progress())
    });
    assert!(said.contains("certificate"), "{said}");
}

/// Two projects of one repository each, `<prefix>0` and `<prefix>1`,
/// each repository with its main chat.
fn two_projects(prefix: &str) -> Option<World> {
    let mut catalog = heiko_ui_remote::catalog::Catalog::default();
    let mut runs = Vec::new();
    for p in 0..2 {
        let project = format!("{prefix}{p}");
        let name = format!("{project}-r0");
        let main = format!("{name}-main");
        catalog.repos.push(heiko_ui_remote::catalog::Repo {
            ..heiko_ui_remote::catalog::Repo::new(
                &*name,
                format!("/home/p/{name}"),
            )
            .in_project(&*project)
        });
        runs.push(projects::run_in(&main, "main", &project, &name));
    }
    catalog.settle_projects();
    Some(World { catalog, runs })
}

/// The case the model found: the phone hides a project of one computer,
/// pairs with the other and closes before it kept the pairing. It
/// starts again on the other computer with none of the first one's
/// state, so it settles on what that computer shows.
#[test]
fn a_phone_that_closed_mid_pairing_keeps_nothing_of_the_other_computer() {
    let mut m =
        Machine::with_worlds(vec![two_projects("a"), two_projects("b")]);
    m.pair_with(1);
    m.settle();
    m.change_project(&heiko_ui_plugin::ProjectId::from("b0"), true);
    m.settle();
    m.pair_and_close_with(0);
    m.settle();
    // Killed as the computer saved the pairing, the phone may not have
    // written its new credentials yet: then it is still the first
    // computer's, and keeps that one's state. Either way it shows the
    // state of the computer it is paired with, and none of the other's.
    let paired = m.paired.as_ref().expect("paired").computer;
    let theirs = m.computers[paired]
        .workspace
        .read_with(&m.computers[paired].cx, |ws, _| ws.synced().crdt);
    let phone = m.phone();
    let shown = phone
        .workspace
        .read_with(&phone.cx, |ws, _| ws.synced().crdt == theirs);
    assert!(shown, "the phone kept the other computer's state");
}

/// The phone goes from one computer to the other, as a person does when
/// the first stops answering: it shows the second's views, not the
/// first's (an example the model reaches too, here every run).
#[test]
fn a_phone_that_switches_shows_the_new_computers_views() {
    let mut m = Machine::new(2);
    m.pair_with(0);
    m.settle();
    let runtime = &m.runtime;
    m.computers[0].proxy.moved(runtime, "127.0.0.1");
    m.settle();
    m.pair_with(1);
    m.settle();
    let phone = m.phone();
    let drawn = phone.workspace.read_with(&phone.cx, |ws, _| sidebar(ws));
    assert_eq!(drawn, vec!["tag: \"computer 1\" said 0".to_owned()]);
}

/// The case the model found: the phone pairs with the second computer by
/// typing; the person there hides a project, the phone's network goes
/// and comes back, and the host adds a repository to the hidden
/// project, which lists it again. The app starts again and shows it
/// listed, as the computer does, rather than hidden by what every
/// interface shared of the hiding.
#[test]
fn a_project_listed_again_by_a_new_repository_stays_listed_on_the_phone() {
    let mut m =
        Machine::with_worlds(vec![two_projects("a"), two_projects("b")]);
    m.pair_by_typing_with(1);
    m.settle();
    let b0 = heiko_ui_plugin::ProjectId::from("b0");
    let computer = &mut m.computers[1];
    computer
        .workspace
        .update(&mut computer.cx, |ws, cx| ws.remove_project(&b0, cx));
    computer.cx.run_until_parked();
    m.settle();
    m.network(false);
    m.settle();
    m.network(true);
    m.settle();
    let computer = &mut m.computers[1];
    let mut catalog = computer
        .workspace
        .read_with(&computer.cx, |ws, _| ws.catalog().clone());
    let repo = projects::host::add_repo(&mut catalog, &b0, "b0-added-2");
    let project = catalog.project(&b0).unwrap().clone();
    computer.workspace.update(&mut computer.cx, |ws, cx| {
        ws.apply(
            HostUpdate::Repo {
                project,
                repo: Box::new(repo),
            },
            cx,
        )
    });
    computer.cx.run_until_parked();
    m.settle();
    m.restart();
    m.settle();
    let phone = m.phone();
    let listed = phone
        .workspace
        .read_with(&phone.cx, |ws, _| ws.catalog().is_listed_project(&b0));
    assert!(listed, "the phone hid a project its computer lists again");
}
