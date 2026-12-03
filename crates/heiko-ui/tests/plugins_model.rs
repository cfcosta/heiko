//! Plugins composed by the kernel (ADR 0045), drawn on the computer and
//! on phones that draw what the computer builds (ADR 0046), against what
//! a person who used any of them must see on all of them.
//!
//! The process installs every plugin heiko has, with its host half, and
//! three probes of the test's own: each draws a banner over a run with
//! buttons, a section, an input and a link, a status line, a sidebar
//! entry, a repository menu entry and a page, all from its state in the
//! run and its UI state, and logs every action it is handed. Two of the
//! probes contribute to the banner with the same order, so the registry
//! decides between them; each probe fills a slot of its own.
//!
//! The computer is the real `Workspace` over that registry. The host's
//! part this test needs is the glue `heiko-ui`'s host and phone server
//! put between a workspace and the network, done here in a few lines:
//! a plugin's record is stored and folded, a UI event is applied, saved
//! as JSON and echoed, and a phone's asks, drops and calls go to the
//! computer's `ask_views`, `drop_views` and `answer_call`. Phones reach
//! it through the real feed, outbox and encoding, in process: what the
//! network does is the test's to pick, message by message, including
//! dropping a phone and bringing it back, and restarting the computer.
//!
//! Checked after every step: the computer shows the UI state the host
//! saved; what the host stored, folded again, and that state, read back
//! from JSON, are what the computer shows (a restart here would change
//! nothing); each plugin's part of a point is the same alone as among
//! the others; what the computer builds for its own window is what it
//! draws; a plugin's sidebar entry opens that plugin's page; and the
//! probes' buttons are drawn whole, at their own size, inside the
//! window. Each click, on any device, reaches the plugin that drew what
//! was clicked. Once every message has arrived, every phone shows what
//! the computer shows, and draws the trees the computer builds for it.
//!
//! The world is several projects of one to three repositories each (ADR
//! 0075), the run's own first. Each probe's host half keeps a note for
//! each project, which the project's menu shows, and the person keeps a
//! probe's settings for one project; the person hides and renames
//! projects and removes repositories, the host adds and moves them and
//! has news of a project. Checked after every step: a plugin's data and
//! settings for a project are that project's, whatever was hidden,
//! renamed, moved or restarted, and what a probe draws on a project's
//! menu is of that project and no other, down to where its link leads.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex, Once},
};

use gpui::{
    Bounds,
    Entity,
    Modifiers,
    Pixels,
    TestAppContext,
    VisualTestContext,
    px,
    size,
};
use hegel::{
    HealthCheck,
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_agent::tool::RunId;
use heiko_remote::{
    Down,
    FeedCursor,
    Up,
    feed::{Feed, Joined},
    outbox::Outbox,
};
use heiko_ui::{hosted, mirror};
use heiko_ui_kit::assets::Icon;
use heiko_ui_plugin::{
    Fold,
    HostCx,
    HostHalf,
    Link,
    Manifest,
    NavEntry,
    Page,
    PluginInfo,
    PluginValue,
    Point,
    PointCx,
    ProjectId,
    RunCtx,
    RunCx,
    Services,
    UiPlugin,
    UiState,
    ViewCx,
    points::{self, AtApp, AtProject, AtRun},
    slots::{Fills, PICKS, Slot, chosen},
    tree::{Kind, Node, draft_key, open_key},
    wire::{Built, View, ViewKey, Wired},
};
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::{self, Catalog, Repo},
    pairing::PairingUpdate,
    phones::PhoneUp,
    plugins,
    remote,
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::Synced,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::common::projects::{
    self,
    World,
    assert_data_stays_home,
    assert_projects_hold,
};

/// The repository the run is in, and the run: its main chat.
const REPO: &str = "repo";
const MAIN: &str = "main";

fn main_run() -> RunId {
    RunId(MAIN.into())
}

/// The probes' names, and the order each contributes its banner at: the
/// first two tie, so the registry's order puts one above the other.
const PROBES: [&str; 3] = ["probe-a", "probe-b", "probe-c"];
const ORDERS: [i32; 3] = [0, 0, -1];

/// Every action a probe was handed, on whichever device it was drawn:
/// the probe, the action, and its arguments.
static ACTED: Mutex<Vec<(String, String, Value)>> = Mutex::new(Vec::new());

fn acted() -> Vec<(String, String, Value)> {
    ACTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// A slot's filler, as the probes fill theirs: who it is.
trait Probed: Send + Sync {
    fn who(&self) -> &'static str;
}

struct Filler(&'static str);

impl Probed for Filler {
    fn who(&self) -> &'static str {
        self.0
    }
}

/// `test.alpha`'s declared order: the rival, registered after the
/// probes, fills it first.
const ALPHA_ORDER: [&str; 2] = ["rival", "probe-a"];

/// The slots the probes fill: `probe-a` the first, which the rival can
/// fill too, and `probe-b` the second.
const SLOTS: [Slot<dyn Probed>; 2] =
    [Slot::new("test.alpha"), Slot::new("test.beta")];

/// What a probe folds from the records it publishes: how many times its
/// button was pressed in the run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Bumps {
    n: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Bump {
    by: u32,
}

impl Fold for Bumps {
    type Record = Bump;

    fn apply(&mut self, record: Bump, _run: &mut dyn RunCx) {
        self.n += record.by;
    }
}

/// What a probe's host half keeps of one project: whose it is, and a
/// number that grows with each news of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Note {
    project: String,
    n: u64,
}

/// What a probe's line on a project's menu says of `note`.
fn note_line(probe: &str, note: &Note) -> String {
    format!("{probe} keeps {} of [{}]", note.n, note.project)
}

/// A plugin of the test's own: see the module docs.
struct Probe<const N: usize>;

/// The probe's draft, as its UI state has it.
fn draft<P: UiPlugin>(view: &ViewCx<'_, P>) -> String {
    view.ui_value(&draft_key("draft"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

impl<const N: usize> Probe<N> {
    /// Its banner over a run: what it counted and holds, a button in a
    /// row and one in the column, a section, and an input.
    fn banner(view: &ViewCx<'_, Self>) -> Node {
        let name = PROBES[N];
        let n = view.state.map_or(0, |state| state.n);
        Node::stack([
            Node::text(format!("{name}: {n} bumps, draft {:?}", draft(view))),
            Node::row([
                button(&format!("{name} bump"), "bump", json!({ "by": 1 })),
                Node::Link {
                    label: format!("{name} page"),
                    to: Link::page("page"),
                },
            ]),
            button(&format!("{name} mark"), "mark", json!({ "probe": name })),
            Node::Section {
                small: false,
                lead: Vec::new(),
                id: "details".into(),
                title: format!("{name} details"),
                open: false,
                children: vec![Node::text(format!("{name} is open"))],
            },
            Node::Input {
                id: "draft".into(),
                placeholder: Some(format!("{name} draft")),
                multiline: false,
                submit: None,
                keep: false,
                secret: false,
                focus: None,
            },
        ])
    }
}

fn button(label: &str, action: &str, args: Value) -> Node {
    Node::Button {
        label: label.to_owned(),
        action: action.to_owned(),
        args,
        kind: Kind::Secondary,
        icon: None,
        size: Default::default(),
        wide: false,
        detail: None,
    }
}

impl<const N: usize> UiPlugin for Probe<N> {
    type State = Bumps;
    type Data = ();
    type ProjectData = Note;
    type Settings = ();

    fn name(&self) -> &'static str {
        PROBES[N]
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        ACTED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((PROBES[N].to_owned(), action.to_owned(), args.clone()));
        if action == "bump"
            && let Some(run) = view.run
        {
            let by = args["by"].as_u64().unwrap_or(1) as u32;
            view.handle.record(&run.id, Bump { by });
        }
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        let slots: Vec<&str> =
            SLOTS.get(N).map(Slot::name).into_iter().collect();
        heiko_ui_plugin::Declaration::new().fills(&slots)
    }

    fn manifest(&self) -> Manifest<Self> {
        let name = PROBES[N];
        Manifest::new()
            .contribute_at(points::RUN_BANNER, ORDERS[N], |_, view| {
                Some(Self::banner(view))
            })
            .status(|state: &Bumps| Some(format!("{} bumps", state.n)))
            .contribute(points::SIDEBAR, move |_, _| {
                Some(NavEntry::new(
                    format!("{name} entry"),
                    Icon::Plug,
                    Link::page("page"),
                ))
            })
            .contribute(points::PROJECT_MENU, move |at: &AtProject, view| {
                // Its note for the project the menu is of, and no other.
                let note = view
                    .project(at.project.as_str())
                    .cloned()
                    .unwrap_or_default();
                Some(Node::stack([
                    Node::Link {
                        label: format!("{name} notes"),
                        to: Link::page("page")
                            .param("project", at.project.as_str()),
                    },
                    Node::text(note_line(name, &note)),
                ]))
            })
            .page(Page::new("page", move |view| {
                Node::stack([
                    Node::text(format!("{name} page, draft {:?}", draft(view))),
                    button(&format!("{name} page mark"), "mark", json!({})),
                ])
            }))
    }
}

/// What a probe keeps on the host: nothing.
#[derive(Default)]
struct Kept;

struct ProbeHost<const N: usize>;

impl<const N: usize> HostHalf for ProbeHost<N> {
    type Plugin = Probe<N>;
    type Host = Kept;

    async fn agent_plugins(
        &self,
        _host: &Kept,
        _run: &RunCtx,
        _settings: &(),
    ) -> anyhow::Result<Vec<Box<dyn heiko_agent::plugin::Plugin>>> {
        Ok(Vec::new())
    }

    async fn catalog(
        &self,
        _host: &Kept,
        _cx: &HostCx,
        _settings: &(),
    ) -> PluginInfo {
        PluginInfo {
            description: "A probe of the plugins model".into(),
            ..Default::default()
        }
    }

    fn fill(&self, _host: &Kept, fills: &mut Fills) {
        if let Some(slot) = SLOTS.get(N) {
            fills.fill(slot, Arc::new(Filler(PROBES[N])) as Arc<dyn Probed>);
        }
    }
}

/// Installs heiko's plugins, each with its host half, and the probes: the
/// process's registry, once.
fn install() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        plugins::install(
            heiko::plugins()
                .with(Probe::<0>)
                .host(ProbeHost::<0>)
                .with(Probe::<1>)
                .host(ProbeHost::<1>)
                .with(Probe::<2>)
                .host(ProbeHost::<2>)
                // Registered last, and first in the slot's order: the
                // order decides, not the registration.
                .with(Rival)
                .host(RivalHost)
                .slot_order(&SLOTS[0], &ALPHA_ORDER),
        )
    });
}

/// Every plugin's host state, made once as a host makes them: what
/// fills the slots.
struct Hosting {
    hosted: Vec<hosted::Hosted>,
    _cx: HostCx,
    _runtime: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

static HOSTING: LazyLock<Hosting> = LazyLock::new(|| {
    install();
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let cx = HostCx::new(
        store,
        runtime.handle().clone(),
        Services::default()
            .with(heiko_ui_plugin::ConfigDir(dir.path().join("config"))),
        dir.path().to_owned(),
        Vec::new(),
        Arc::new(|_| {}),
    );
    let hosted = runtime.block_on(hosted::host_all(&cx));
    Hosting {
        hosted,
        _cx: cx,
        _runtime: runtime,
        _dir: dir,
    }
});

/// Who fills each slot the kernel and the probes declare: the forge by
/// its id, a probe's by the probe, version control by being filled.
fn slot_table(fills: &Fills) -> BTreeMap<&'static str, Option<String>> {
    let mut table = BTreeMap::new();
    table.insert(
        heiko_ui_plugin::vcs::VCS.name(),
        fills
            .get(&heiko_ui_plugin::vcs::VCS)
            .map(|_| "version control".to_owned()),
    );
    table.insert(
        heiko_ui_plugin::forge::FORGE.name(),
        fills
            .get(&heiko_ui_plugin::forge::FORGE)
            .map(|forge| forge.id().to_owned()),
    );
    for slot in &SLOTS {
        table.insert(
            slot.name(),
            fills.get(slot).map(|filler| filler.who().to_owned()),
        );
    }
    table
}

/// The catalog the host starts with: the run's repository with its main
/// chat, a project of its own, then `world`'s projects; every plugin of
/// the registry, with its UI; and each probe's note for each project.
fn catalog(world: &World) -> Catalog {
    let mut catalog = world.clone().after(own_catalog(), Vec::new()).catalog;
    for project in &mut catalog.projects {
        for probe in PROBES {
            let note = Note {
                project: project.id.0.clone(),
                n: 0,
            };
            project
                .plugins
                .insert(probe.to_owned(), PluginValue::typed(note));
        }
    }
    catalog
}

/// The catalog of the run's own repository alone.
fn own_catalog() -> Catalog {
    Catalog {
        plugins: plugins::registry()
            .plugins()
            .map(|plugin| catalog::PluginInfo {
                name: plugin.name().to_owned(),
                description: String::new(),
                reach: heiko_ui_plugin::Reach {
                    seams: Vec::new(),
                    ..Default::default()
                },
                page: None,
                group: Default::default(),
                note: None,
                entries: Vec::new(),
                settings: plugin.has_settings(),
                ui: true,
                rewrites_keep_transcript: plugin.rewrites_keep_transcript(),
                accent: plugin.declaration().accent,
            })
            .collect(),
        repos: vec![Repo {
            main: Some(main_run()),
            ..Repo::new(REPO, "")
        }],
        slots: {
            let fills = hosted::fills(&HOSTING.hosted);
            fills
                .slots()
                .into_iter()
                .map(|slot| catalog::SlotInfo {
                    name: slot.to_owned(),
                    candidates: fills.candidates(slot),
                })
                .collect()
        },
        ..Default::default()
    }
}

/// The runs as the host's history makes them: the main chat, with
/// every record stored with it folded in order, chats forked from it,
/// whose rows lie under the project's menu, and then the `others`, of
/// the other projects; before them the main chats of the repositories
/// `added` since, the newest first.
fn runs_from(
    records: &[(RunId, String, Value)],
    others: &[RunView],
    added: &[RunView],
) -> Vec<RunView> {
    let mut run =
        RunView::new(main_run(), "main", "coder", "gpt-5.5").in_repo(REPO);
    for (id, plugin, body) in records {
        if *id == run.id {
            run.fold(plugin, body);
        }
    }
    let chats = (0..CHATS).map(|n| {
        RunView::new(
            RunId(format!("chat-{n}").into()),
            "a chat",
            "coder",
            "gpt-5.5",
        )
        .in_repo(REPO)
        .with_origin(heiko_ui_remote::view::Origin::Fork {
            from: main_run(),
            turn: 0,
        })
    });
    // A repository's main chat is listed after the runs there when it
    // was added, as the host's update lists it.
    std::iter::once(run)
        .chain(chats)
        .chain(others.iter().cloned())
        .chain(added.iter().cloned())
        .collect()
}

/// How many chats the repository has besides its main.
const CHATS: usize = 6;

/// A phone's end of the network.
struct PhoneLink {
    /// Its connection, while it has one.
    conn: Option<u32>,
    /// What the computer sent that has not arrived.
    down: VecDeque<Down>,
    /// What the phone sent on its connection that has not arrived.
    up: VecDeque<Up>,
    /// What the phone asked that the computer has not taken.
    outbox: Outbox,
    /// The last request the computer took from it.
    taken: Option<u64>,
    /// The last numbered message it applied.
    last: Option<FeedCursor>,
    /// It needs a snapshot the computer has not sent.
    waiting: bool,
}

/// The network between the computer and its phones.
struct Wire {
    feed: Feed<u32>,
    links: Vec<PhoneLink>,
    next_conn: u32,
}

impl Wire {
    /// Sends what the computer applied, as the phone server does: kept
    /// and numbered, or only to the phones there now.
    fn send(&mut self, update: &HostUpdate) {
        let Some(body) = mirror::to_phones(update) else {
            return;
        };
        let payload = heiko_remote::Payload::new(body);
        let (down, to) = if mirror::transient(update) {
            self.feed.transient(payload)
        } else {
            self.feed.broadcast(payload)
        };
        for link in &mut self.links {
            if link.conn.is_some_and(|conn| to.contains(&conn)) {
                link.down.push_back(down.clone());
            }
        }
    }

    fn connect(&mut self, phone: usize) {
        let conn = self.next_conn;
        self.next_conn += 1;
        let link = &mut self.links[phone];
        link.conn = Some(conn);
        match self.feed.join(conn, link.last) {
            Joined::Replay(missed) => link.down.extend(missed),
            Joined::NeedSnapshot => link.waiting = true,
        }
        let pending: Vec<Up> = link.outbox.pending().collect();
        link.up.extend(pending);
    }

    /// `phone`'s connection drops: what was on its way is lost, both
    /// ways; its outbox keeps what was not taken.
    fn drop_phone(&mut self, phone: usize) -> bool {
        let link = &mut self.links[phone];
        let Some(conn) = link.conn.take() else {
            return false;
        };
        link.down.clear();
        link.up.clear();
        link.waiting = false;
        self.feed.leave(conn);
        true
    }

    fn settled(&self) -> bool {
        self.links.iter().all(|link| {
            link.conn.is_some()
                && link.down.is_empty()
                && link.up.is_empty()
                && link.outbox.is_empty()
                && !link.waiting
        })
    }
}

struct Device {
    workspace: Entity<Workspace>,
    cx: VisualTestContext,
}

impl Device {
    fn read<R>(&mut self, f: impl FnOnce(&Workspace) -> R) -> R {
        self.workspace.read_with(&self.cx, |ws, _| f(ws))
    }

    fn synced(&mut self) -> Synced {
        self.read(Workspace::synced)
    }

    /// Where the run is drawn, its banners and plugins' lines.
    fn at_run(&mut self) -> AtRun {
        self.read(|ws| AtRun {
            run: ws.run(&main_run()).expect("the run is shown").info(),
        })
    }

    /// Draws one fresh frame on the window so `debug_bounds` reflects what
    /// was applied since the last frame.
    fn draw(&mut self) {
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
        self.cx.run_until_parked();
    }

    /// Where `selector` was drawn on the last frame (call [`Self::draw`]
    /// first if the window changed since).
    fn bounds_drawn(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        // gpui keeps the selectors it looks up; intern once per distinct
        // selector so repeated invariant checks do not leak allocations.
        static INTERNED: LazyLock<Mutex<BTreeMap<String, &'static str>>> =
            LazyLock::new(Mutex::default);
        let key: &'static str = {
            let mut map = INTERNED.lock().unwrap();
            map.entry(selector.to_owned()).or_insert_with(|| {
                Box::leak(selector.to_owned().into_boxed_str())
            })
        };
        self.cx.debug_bounds(key)
    }

    /// Where `selector` is drawn now. The window draws first: what the
    /// host applied since its last frame moved things, and a click is
    /// dispatched on a fresh frame.
    fn bounds(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        self.draw();
        self.bounds_drawn(selector)
    }

    /// A click at `bounds`. A dialog covers the whole window and takes
    /// every click, so none is open.
    fn click(&mut self, bounds: Bounds<Pixels>) {
        let dialog = self.read(|ws| {
            ws.alert()
                .map(|(title, message)| format!("{title}: {message}"))
        });
        assert_eq!(dialog, None, "a dialog covers what is clicked");
        self.cx.simulate_click(bounds.center(), Modifiers::none());
        self.cx.run_until_parked();
    }

    fn open(&mut self, route: Route) {
        self.workspace
            .update(&mut self.cx, |ws, cx| ws.navigate(route, cx));
        self.cx.run_until_parked();
    }
}

/// Who acts: the computer, or a phone.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Who {
    Computer,
    Phone(usize),
}

/// What reached the host, in order: the computer's own requests, and
/// each phone's as the computer takes them, with any Class A CRDT delta
/// stamped by the sending device.
type Inbox = Rc<
    RefCell<
        VecDeque<(
            Option<usize>,
            WorkspaceEvent,
            Option<heiko_ui_remote::class_a::ClassAState>,
        )>,
    >,
>;

/// What the host keeps: the records stored with the run, the UI state it
/// saved, and the Class A CRDT state it saved.
#[derive(Default)]
struct Stored {
    records: Vec<(RunId, String, Value)>,
    ui: UiState,
    /// `ui`, as written to `ui.json`.
    saved: String,
    /// Class A CRDT state, as written to `crdt.cbor`.
    crdt: heiko_ui_remote::class_a::ClassAState,
    /// What fills the slots, with the picks the host took, as `heiko-ui`'s
    /// host keeps them.
    slots: Fills,
    /// The projects and repositories it lists, with each plugin's data
    /// and settings for them: what its catalog says.
    catalog: Catalog,
    /// The other projects' runs, as its store has them.
    others: Vec<RunView>,
    /// The main chats of the repositories added since, in order.
    added: Vec<RunView>,
}

impl Stored {
    fn new(world: &World) -> Self {
        let ui = UiState::default();
        Self {
            catalog: catalog(world),
            others: world.runs.clone(),
            added: Vec::new(),
            records: Vec::new(),
            saved: serde_json::to_string(&ui).unwrap(),
            crdt: heiko_ui_remote::class_a::ClassAState::default(),
            slots: slots_from(&ui),
            ui,
        }
    }
}

/// The slots as a host starting with `ui` fills them.
fn slots_from(ui: &UiState) -> Fills {
    let mut fills = hosted::fills(&HOSTING.hosted);
    fills.picks_from(ui);
    fills
}

/// Who must fill `test.alpha`: the person's pick, else the first in its
/// declared order, of those in `hosted`.
fn alpha_filler(hosted: &[&str], ui: &UiState) -> Option<String> {
    let candidates: Vec<String> = ALPHA_ORDER
        .iter()
        .filter(|name| hosted.contains(name))
        .map(|name| (*name).to_owned())
        .collect();
    let pick = ui.get(PICKS, SLOTS[0].name()).and_then(Value::as_str);
    chosen(&candidates, pick).map(str::to_owned)
}

struct Heiko {
    app: TestAppContext,
    computer: Device,
    phones: Vec<Device>,
    wire: Rc<RefCell<Wire>>,
    inbox: Inbox,
    host: Stored,
    /// The computer applied something that may change a phone's view.
    refresh: Rc<RefCell<bool>>,
    /// The plugins each phone's calls named, in order.
    calls: Vec<Rc<RefCell<Vec<String>>>>,
    /// The bumps clicked, by probe: what the run must count once every
    /// click arrived.
    bumped: BTreeMap<&'static str, u32>,
    /// How many times the computer restarted, for its feed's numbers.
    restarts: u64,
    /// The last number given to a note, a name or settings: each is
    /// told apart.
    news: u64,
}

/// The points the model looks at, each drawn at the run, the app or
/// a project.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    Banner,
    Status,
    Sidebar,
    ProjectMenu(ProjectId),
}

impl Heiko {
    /// The places the model looks at: the run's, the app's, and the menu
    /// of each project the host lists.
    fn places(&self) -> Vec<Place> {
        [Place::Banner, Place::Status, Place::Sidebar]
            .into_iter()
            .chain(
                self.host
                    .catalog
                    .projects
                    .iter()
                    .map(|project| Place::ProjectMenu(project.id.clone())),
            )
            .collect()
    }

    fn new(phones: usize, world: &World) -> Self {
        install();
        let app = TestAppContext::single();
        app.update(heiko_ui_remote::init);
        let wire = Rc::new(RefCell::new(Wire {
            feed: Feed::new(0),
            links: (0..phones)
                .map(|_| PhoneLink {
                    conn: None,
                    down: VecDeque::new(),
                    up: VecDeque::new(),
                    outbox: Outbox::new(0),
                    taken: None,
                    last: None,
                    waiting: false,
                })
                .collect(),
            next_conn: 0,
        }));
        let inbox = Inbox::default();
        let refresh = Rc::new(RefCell::new(false));
        let host = Stored::new(world);
        let computer = computer(&app, &host, &wire, &inbox, &refresh);

        let mut calls = Vec::new();
        let phones = (0..phones)
            .map(|phone| {
                let mut cx = app.clone();
                let window = cx.add_window(|window, cx| {
                    Workspace::new(
                        "phone",
                        Vec::new(),
                        Catalog::default(),
                        window,
                        cx,
                    )
                });
                let workspace = window.root(&mut cx).unwrap();
                let mut phone_cx =
                    VisualTestContext::from_window(window.into(), &cx);
                phone_cx.simulate_resize(size(px(400.), px(844.)));
                workspace.update(&mut phone_cx, |ws, _| ws.draw_remote_views());
                let called = Rc::new(RefCell::new(Vec::new()));
                calls.push(called.clone());
                // What the person asks for goes up, as `remote` sends it.
                let up = wire.clone();
                phone_cx.update(|_, cx| {
                    cx.subscribe(
                        &workspace,
                        move |_, event: &WorkspaceEvent, _| {
                            if let WorkspaceEvent::PluginCall {
                                plugin, ..
                            } = event
                            {
                                called.borrow_mut().push(plugin.clone());
                            }
                            if !event.from_phone() {
                                return;
                            }
                            let Some(body) = remote::to_computer(
                                &PhoneUp::Event(event.clone()),
                            ) else {
                                return;
                            };
                            let mut wire = up.borrow_mut();
                            let link = &mut wire.links[phone];
                            let request = link.outbox.push(body);
                            if link.conn.is_some() {
                                link.up.push_back(request);
                            }
                        },
                    )
                    .detach();
                });
                wire.borrow_mut().connect(phone);
                Device {
                    workspace,
                    cx: phone_cx,
                }
            })
            .collect();
        let mut heiko = Self {
            app,
            computer,
            phones,
            wire,
            inbox,
            host,
            refresh,
            calls,
            bumped: BTreeMap::new(),
            restarts: 0,
            news: 0,
        };
        heiko.settle();
        for phone in 0..heiko.phones.len() {
            heiko.phones[phone].open(Route::Run(main_run()));
        }
        heiko.settle();
        heiko
    }

    fn device(&mut self, who: Who) -> &mut Device {
        match who {
            Who::Computer => &mut self.computer,
            Who::Phone(phone) => &mut self.phones[phone],
        }
    }

    fn who(&self, tc: &TestCase) -> Who {
        if tc.draw(gs::booleans()) {
            return Who::Computer;
        }
        let last = self.phones.len() - 1;
        Who::Phone(tc.draw(gs::integers().min_value(0).max_value(last)))
    }

    /// The host does what reached it, as `heiko-ui`'s host and phone
    /// server do, until nothing is left: records are stored and folded,
    /// UI events saved and echoed, phones' asks answered, and the views
    /// phones draw built again after a change.
    fn host_settles(&mut self) {
        loop {
            self.computer.cx.run_until_parked();
            let next = self.inbox.borrow_mut().pop_front();
            let Some((from, event, delta)) = next else {
                if !std::mem::take(&mut *self.refresh.borrow_mut()) {
                    return;
                }
                let changed = self
                    .computer
                    .workspace
                    .update(&mut self.computer.cx, |ws, _| ws.refresh_views());
                if let Some(changed) = changed {
                    self.wire.borrow_mut().send(&changed);
                }
                continue;
            };
            let computer = &mut self.computer;
            let has_crdt_delta = delta.is_some();
            if let Some(delta) = delta {
                heiko_crdt::store::JoinSemilattice::join(
                    &mut self.host.crdt,
                    delta.clone(),
                );
                computer.workspace.update(&mut computer.cx, |ws, cx| {
                    ws.apply(HostUpdate::ClassADelta(Box::new(delta)), cx)
                });
            }
            match event {
                WorkspaceEvent::Ui { event, .. } => {
                    if has_crdt_delta {
                        self.host.crdt.project_ui(&mut self.host.ui);
                        if event.plugin == PICKS {
                            self.host.slots.picks_from(&self.host.ui);
                        }
                        self.host.saved =
                            serde_json::to_string(&self.host.ui).unwrap();
                    } else {
                        self.host.ui.apply(&event);
                        // A pick holds from now on, as `Host::set_ui` does.
                        if event.plugin == PICKS {
                            self.host.slots.pick(
                                &event.key,
                                event.value.as_ref().and_then(Value::as_str),
                            );
                        }
                        self.host.saved =
                            serde_json::to_string(&self.host.ui).unwrap();
                        computer
                            .workspace
                            .update(&mut computer.cx, |ws, cx| {
                                ws.apply(HostUpdate::Ui(event), cx)
                            });
                    }
                }
                WorkspaceEvent::PluginRecord {
                    run, plugin, body, ..
                } => {
                    self.host.records.push((
                        run.clone(),
                        plugin.clone(),
                        body.clone(),
                    ));
                    computer.workspace.update(&mut computer.cx, |ws, cx| {
                        ws.apply(
                            HostUpdate::PluginRecord { run, plugin, body },
                            cx,
                        )
                    });
                }
                WorkspaceEvent::PluginCall {
                    id,
                    plugin,
                    origin,
                    layout,
                    call,
                } => {
                    computer.workspace.update(&mut computer.cx, |ws, cx| {
                        ws.answer_call(id, &plugin, &origin, layout, &call, cx)
                    });
                }
                WorkspaceEvent::AskViews(keys) => {
                    let phone = from.expect("only a phone asks for views");
                    let answers =
                        computer.workspace.update(&mut computer.cx, |ws, _| {
                            ws.ask_views(&format!("phone-{phone}"), keys)
                        });
                    self.wire.borrow_mut().send(&answers);
                }
                WorkspaceEvent::DropViews(keys) => {
                    let phone = from.expect("only a phone drops views");
                    computer.workspace.update(&mut computer.cx, |ws, _| {
                        ws.drop_views(&format!("phone-{phone}"), &keys)
                    });
                }
                // The host's list of projects, as `heiko-ui`'s host keeps
                // it: each request changes it, and a new catalog goes
                // out. (A hiding's delta was joined above.)
                WorkspaceEvent::HideProject { project, .. } => {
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
                // A project's own copy of a plugin's settings, kept
                // under the project's id, or dropped.
                WorkspaceEvent::PluginSettings {
                    plugin,
                    project: Some(project),
                    settings,
                } => {
                    self.host_lists(|catalog| {
                        let own = catalog
                            .project_plugin_settings
                            .entry(project.clone())
                            .or_default();
                        match settings {
                            Some(settings) => {
                                own.insert(
                                    plugin,
                                    PluginValue::from_json(settings),
                                );
                            }
                            None => {
                                own.remove(&plugin);
                            }
                        }
                        if own.is_empty() {
                            catalog.project_plugin_settings.remove(&project);
                        }
                    });
                }
                _ => {}
            }
        }
    }

    /// Presses `probe`'s button over the run on `who`, when it is drawn
    /// there: the probe that drew it, and only it, is handed the action.
    fn bump(&mut self, probe: &'static str, who: Who) -> bool {
        let device = self.device(who);
        let Some(bounds) = device.bounds(&format!("button:{probe} bump"))
        else {
            return false;
        };
        let before = acted().len();
        device.click(bounds);
        *self.bumped.entry(probe).or_default() += 1;
        match who {
            Who::Computer => {
                let acted = acted();
                assert_eq!(
                    acted[before..]
                        .iter()
                        .map(|(plugin, action, _)| (
                            plugin.as_str(),
                            action.as_str()
                        ))
                        .collect::<Vec<_>>(),
                    [(probe, "bump")],
                    "the click reached another plugin"
                );
            }
            Who::Phone(phone) => {
                let called = self.calls[phone].borrow().last().cloned();
                assert_eq!(called.as_deref(), Some(probe), "the phone's call");
            }
        }
        self.host_settles();
        true
    }

    /// The run counts every click of each probe, on whichever device it
    /// was pressed.
    fn assert_bumps_counted(&mut self) {
        let at = self.computer.at_run();
        let statuses = self.computer.read(|ws| {
            ws.contributions_named(points::STATUS, |_| Some(&at))
                .into_iter()
                .map(|(plugin, status)| (plugin.to_owned(), status.state))
                .collect::<BTreeMap<_, _>>()
        });
        for probe in PROBES {
            let bumped = self.bumped.get(probe).copied().unwrap_or(0);
            assert_eq!(
                statuses.get(probe).map(String::as_str),
                Some(format!("{bumped} bumps").as_str()),
                "{probe} counts its clicks"
            );
        }
    }

    /// The host adds the repository `name` to the project `to` and says
    /// so as `Host::add_repo` does: the project, the repository and its
    /// main chat in one update, which opens the chat only for a device
    /// that waits on a new run. A device at a run stays there.
    fn host_adds_repo(&mut self, to: &ProjectId, name: &str) {
        let (repo, main) =
            projects::host::add_repo(&mut self.host.catalog, to, name);
        self.host.added.push(main.clone());
        let project = self.host.catalog.project(to).expect("listed").clone();
        let computer = &mut self.computer;
        computer.workspace.update(&mut computer.cx, |ws, cx| {
            ws.apply(
                HostUpdate::Repo {
                    project,
                    repo: Box::new(repo),
                    main: Some(Box::new(main)),
                },
                cx,
            )
        });
    }

    /// The host changes its list with `change` and sends the catalog it
    /// has then, as `Host::catalog_changed` does.
    fn host_lists(&mut self, change: impl FnOnce(&mut Catalog)) {
        change(&mut self.host.catalog);
        let catalog = self.host.catalog.clone();
        let computer = &mut self.computer;
        computer.workspace.update(&mut computer.cx, |ws, cx| {
            ws.apply(HostUpdate::catalog(catalog), cx)
        });
    }

    /// The projects `who` lists besides the run's own, which stays: the
    /// model's run is drawn there.
    fn other_projects(&mut self, who: Who) -> Vec<ProjectId> {
        self.device(who).read(|ws| {
            ws.catalog()
                .listed_projects()
                .map(|project| project.id.clone())
                .filter(|id| id != REPO)
                .collect()
        })
    }

    /// The repositories `who` lists besides the run's own.
    fn other_repos(&mut self, who: Who) -> Vec<String> {
        self.device(who).read(|ws| {
            ws.catalog()
                .listed()
                .map(|repo| repo.name.clone())
                .filter(|name| name != REPO)
                .collect()
        })
    }

    /// `phone` connects again, and hears so as its remote tells it.
    fn connect(&mut self, phone: usize) {
        self.wire.borrow_mut().connect(phone);
        let device = &mut self.phones[phone];
        device.workspace.update(&mut device.cx, |ws, cx| {
            ws.update_pairing(
                PairingUpdate::Connected(heiko_demo::computer()),
                cx,
            )
        });
        device.cx.run_until_parked();
    }

    /// Delivers the next message for `phone`: from the computer when
    /// `down`, else to it. Returns whether there was one.
    fn deliver(&mut self, phone: usize, down: bool) -> bool {
        if down {
            let next = self.wire.borrow_mut().links[phone].down.pop_front();
            let Some(next) = next else { return false };
            if let Down::Ack { up } = next {
                self.wire.borrow_mut().links[phone].outbox.taken(up);
                return true;
            }
            let seq = next.seq();
            let device = &mut self.phones[phone];
            for update in remote::updates(next) {
                device
                    .workspace
                    .update(&mut device.cx, |ws, cx| ws.apply(update, cx));
            }
            device.cx.run_until_parked();
            if let Some(seq) = seq {
                let mut wire = self.wire.borrow_mut();
                let cursor = wire.feed.cursor(seq);
                wire.links[phone].last = Some(cursor);
            }
        } else {
            let next = self.wire.borrow_mut().links[phone].up.pop_front();
            let Some(Up::Up { id, body }) = next else {
                return false;
            };
            let taken = {
                let mut wire = self.wire.borrow_mut();
                let link = &mut wire.links[phone];
                link.down.push_back(Down::Ack { up: id });
                let new = link.taken.is_none_or(|last| id > last);
                if new {
                    link.taken = Some(id);
                }
                new
            };
            if !taken {
                return true;
            }
            if let Some(PhoneUp::Event(event)) =
                mirror::from_phone(body.into_vec())
            {
                let delta = event.class_a_stamp().and_then(|(_, d)| d);
                self.inbox
                    .borrow_mut()
                    .push_back((Some(phone), event, delta));
            }
            self.host_settles();
        }
        true
    }

    fn send_snapshot(&mut self, phone: usize) {
        let bodies: Vec<heiko_remote::Payload> = self
            .computer
            .workspace
            .read_with(&self.computer.cx, |ws, _| mirror::snapshot(ws))
            .into_iter()
            .map(heiko_remote::Payload::new)
            .collect();
        let mut wire = self.wire.borrow_mut();
        let conn = wire.links[phone].conn.unwrap();
        let down = wire.feed.snapshot(conn, bodies).unwrap();
        let link = &mut wire.links[phone];
        link.waiting = false;
        link.down.push_back(down);
    }

    /// Everything arrives, phones that dropped come back, and the host
    /// settles.
    fn settle(&mut self) {
        self.host_settles();
        for _ in 0..64 {
            let mut moved = false;
            for phone in 0..self.phones.len() {
                let (conn, waiting) = {
                    let wire = self.wire.borrow();
                    let link = &wire.links[phone];
                    (link.conn, link.waiting)
                };
                if conn.is_none() {
                    self.connect(phone);
                    moved = true;
                    continue;
                }
                if waiting {
                    self.send_snapshot(phone);
                    moved = true;
                }
                while self.deliver(phone, false) {
                    moved = true;
                }
                while self.deliver(phone, true) {
                    moved = true;
                }
                // Each frame draws the places the model looks at, and
                // what it drew without a view, it asks for.
                for place in self.places() {
                    Self::drawn(&mut self.phones[phone], &place);
                }
                let device = &mut self.phones[phone];
                device
                    .workspace
                    .update(&mut device.cx, |ws, cx| ws.ask_for_views(cx));
                device.cx.run_until_parked();
                moved |= !self.wire.borrow().links[phone].up.is_empty();
            }
            if !moved {
                assert!(self.wire.borrow().settled());
                return;
            }
            self.host_settles();
        }
        panic!("the computer and its phones never settled");
    }

    /// What `device` draws at `place`, by plugin, as typed wire outputs.
    fn drawn(
        device: &mut Device,
        place: &Place,
    ) -> Vec<(String, heiko_ui_plugin::wire::WireOut)> {
        let at = device.at_run();
        let wired =
            |outs: Vec<(&'static str, heiko_ui_plugin::wire::WireOut)>| {
                outs.into_iter()
                    .map(|(plugin, out)| (plugin.to_owned(), out))
                    .collect::<Vec<_>>()
            };
        device.read(|ws| {
            fn of<Cx: PointCx, Out: Wired>(
                ws: &Workspace,
                point: Point<Cx, Out>,
                at: &Cx,
            ) -> Vec<(&'static str, heiko_ui_plugin::wire::WireOut)>
            {
                ws.contributions_named(point, |_| Some(at))
                    .into_iter()
                    .filter_map(|(plugin, out)| Some((plugin, out.to_wire()?)))
                    .collect()
            }
            wired(match place {
                Place::Banner => of(ws, points::RUN_BANNER, &at),
                Place::Status => of(ws, points::STATUS, &at),
                Place::Sidebar => of(ws, points::SIDEBAR, &AtApp),
                Place::ProjectMenu(project) => of(
                    ws,
                    points::PROJECT_MENU,
                    &AtProject::new(project.clone()),
                ),
            })
        })
    }

    /// What `device` draws at `place` from `plugin` alone.
    fn drawn_alone(
        device: &mut Device,
        place: &Place,
        plugin: &str,
    ) -> Vec<heiko_ui_plugin::wire::WireOut> {
        let at = device.at_run();
        device.read(|ws| {
            fn of<Cx: PointCx, Out: Wired>(
                ws: &Workspace,
                point: Point<Cx, Out>,
                at: &Cx,
                plugin: &str,
            ) -> Vec<heiko_ui_plugin::wire::WireOut> {
                ws.contributions_named(point, |name| {
                    (name == plugin).then_some(at)
                })
                .into_iter()
                .filter_map(|(_, out)| out.to_wire())
                .collect()
            }
            match place {
                Place::Banner => of(ws, points::RUN_BANNER, &at, plugin),
                Place::Status => of(ws, points::STATUS, &at, plugin),
                Place::Sidebar => of(ws, points::SIDEBAR, &AtApp, plugin),
                Place::ProjectMenu(project) => of(
                    ws,
                    points::PROJECT_MENU,
                    &AtProject::new(project.clone()),
                    plugin,
                ),
            }
        })
    }

    /// The view the computer builds for `place` in `layout`.
    fn built(
        &mut self,
        place: &Place,
        layout: heiko_ui_plugin::wire::Layout,
    ) -> Vec<(String, heiko_ui_plugin::wire::WireOut)> {
        let at = match place {
            Place::Banner | Place::Status => self.computer.at_run().wire(),
            Place::Sidebar => AtApp.wire(),
            Place::ProjectMenu(project) => {
                AtProject::new(project.clone()).wire()
            }
        }
        .expect("the place crosses");
        let point = match place {
            Place::Banner => points::RUN_BANNER.name,
            Place::Status => points::STATUS.name,
            Place::Sidebar => points::SIDEBAR.name,
            Place::ProjectMenu(_) => points::PROJECT_MENU.name,
        };
        let key = ViewKey {
            view: View::Point {
                point: point.to_owned(),
                at,
            },
            layout,
        };
        match self.computer.read(|ws| ws.build_view(&key)) {
            Built::Outs { outs } => {
                outs.into_iter().map(|out| (out.plugin, out.out)).collect()
            }
            other => panic!("{place:?} built as {other:?}"),
        }
    }

    /// The buttons `who` draws over the run, with the plugin whose tree
    /// has each, where only one plugin's has that label.
    fn buttons(&mut self, who: Who) -> Vec<(String, String)> {
        let banners = Self::drawn(self.device(who), &Place::Banner);
        let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (plugin, tree) in &banners {
            if let Ok(json) = serde_json::to_value(tree) {
                labels(&json, &mut |label| {
                    found
                        .entry(label.to_owned())
                        .or_default()
                        .push(plugin.clone())
                });
            }
        }
        found
            .into_iter()
            .filter(|(label, by)| !label.is_empty() && by.len() == 1)
            .map(|(label, by)| (label, by[0].clone()))
            .collect()
    }

    /// The computer starts again: from what the host stored and the UI
    /// state it saved, with every phone's connection gone.
    fn restart_computer(&mut self) {
        self.host_settles();
        let before = self.computer.synced();
        for phone in 0..self.phones.len() {
            self.wire.borrow_mut().drop_phone(phone);
        }
        self.restarts += 1;
        // Its first message's number is new, as a new server's is.
        self.wire.borrow_mut().feed = Feed::new(self.restarts * 1_000_000);
        self.computer.cx.update(|window, _| window.remove_window());
        self.computer = computer(
            &self.app,
            &self.host,
            &self.wire,
            &self.inbox,
            &self.refresh,
        );
        let after = self.computer.synced();
        assert_synced("the computer after a restart", &before, &after);
        let saved: UiState = serde_json::from_str(&self.host.saved).unwrap();
        let slots = slots_from(&saved);
        assert_eq!(
            format!("{slots:?}"),
            format!("{:?}", self.host.slots),
            "the slots are filled otherwise after a restart"
        );
        self.host.slots = slots;
    }
}

/// The computer's window, as the host attaches it: the runs as stored,
/// the UI state as saved, and what it applies sent to phones.
fn computer(
    app: &TestAppContext,
    host: &Stored,
    wire: &Rc<RefCell<Wire>>,
    inbox: &Inbox,
    refresh: &Rc<RefCell<bool>>,
) -> Device {
    let mut cx = app.clone();
    let runs = runs_from(&host.records, &host.others, &host.added);
    let catalog = host.catalog.clone();
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog, window, cx)
    });
    let workspace = window.root(&mut cx).unwrap();
    let mut computer_cx = VisualTestContext::from_window(window.into(), &cx);
    computer_cx.simulate_resize(size(px(1440.), px(900.)));
    let saved: UiState = serde_json::from_str(&host.saved).unwrap();
    workspace.update(&mut computer_cx, |ws, cx| {
        ws.apply(HostUpdate::UiState(saved), cx);
        if !host.crdt.is_empty() {
            ws.apply(HostUpdate::ClassADelta(Box::new(host.crdt.clone())), cx);
        }
        ws.navigate(Route::Run(main_run()), cx);
        ws.set_mirrored(true);
    });
    let (out, mine, changed) = (wire.clone(), inbox.clone(), refresh.clone());
    computer_cx.update(|_, cx| {
        cx.subscribe(&workspace, move |_, update: &HostUpdate, _| {
            out.borrow_mut().send(update);
            if !matches!(update, HostUpdate::Views { .. }) {
                *changed.borrow_mut() = true;
            }
        })
        .detach();
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            let delta = event.class_a_stamp().and_then(|(_, d)| d);
            mine.borrow_mut().push_back((None, event.clone(), delta));
        })
        .detach();
    });
    computer_cx.run_until_parked();
    Device {
        workspace,
        cx: computer_cx,
    }
}

/// Calls `found` with the label of each button in `tree`'s JSON.
fn labels(tree: &Value, found: &mut impl FnMut(&str)) {
    match tree {
        Value::Object(map) => {
            if map.get("piece").and_then(Value::as_str) == Some("button")
                && let Some(label) = map.get("label").and_then(Value::as_str)
            {
                found(label);
            }
            for value in map.values() {
                labels(value, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                labels(item, found);
            }
        }
        _ => {}
    }
}

/// Fails with the first field `theirs` shows otherwise than `ours`.
fn assert_synced(who: &str, ours: &Synced, theirs: &Synced) {
    if ours == theirs {
        return;
    }
    assert_eq!(theirs.ui_state, ours.ui_state, "{who}: the UI state");
    for (ours, their) in ours.runs.iter().zip(&theirs.runs) {
        assert_eq!(their, ours, "{who}: the run");
    }
    assert_eq!(theirs.runs.len(), ours.runs.len(), "{who}: the runs");
    assert_eq!(theirs.catalog, ours.catalog, "{who}: the catalog");
    assert_eq!(theirs, ours, "{who}");
}

#[hegel::state_machine]
impl Heiko {
    /// A probe's button over the run is pressed, on the computer or a
    /// phone: the probe that drew it, and only it, is handed the action.
    #[rule(weight = 3)]
    fn press_bump(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().max_value(PROBES.len() - 1));
        let who = self.who(&tc);
        if !self.bump(PROBES[n], who) {
            // A phone draws a banner once the computer sent it.
            tc.event("the button was not drawn yet");
        }
    }

    /// Any button drawn over the run, one plugin's alone, is pressed:
    /// what it asks is that plugin's.
    #[rule(weight = 2)]
    fn press_any(&mut self, tc: TestCase) {
        let who = self.who(&tc);
        let buttons = self.buttons(who);
        if buttons.is_empty() {
            tc.event("no button was drawn yet");
            return;
        }
        let (label, plugin) = tc.draw(gs::sampled_from(buttons));
        let device = self.device(who);
        let Some(bounds) = device.bounds(&format!("button:{label}")) else {
            tc.event("the button was laid out of sight");
            return;
        };
        let before = acted().len();
        let asked = self.inbox.borrow().len();
        let device = self.device(who);
        device.click(bounds);
        if label.ends_with(" bump") {
            let probe = PROBES.iter().find(|probe| **probe == plugin);
            if let Some(probe) = probe {
                *self.bumped.entry(probe).or_default() += 1;
            }
        }
        // The computer hands it to the plugin, and what the plugin asks
        // of the host names it.
        if who == Who::Computer {
            for (by, _, _) in &acted()[before..] {
                assert_eq!(*by, plugin, "{label} reached another plugin");
            }
            for (_, event, _) in self.inbox.borrow().iter().skip(asked) {
                let named = match event {
                    WorkspaceEvent::PluginRecord { plugin, .. }
                    | WorkspaceEvent::PluginAct { plugin, .. }
                    | WorkspaceEvent::PluginSettings { plugin, .. }
                    | WorkspaceEvent::PluginFetch { plugin, .. } => plugin,
                    WorkspaceEvent::Ui { event, .. } => &event.plugin,
                    _ => continue,
                };
                assert_eq!(*named, plugin, "{label} asked as another plugin");
            }
        }
        if let Who::Phone(phone) = who {
            let called = self.calls[phone].borrow().last().cloned();
            assert_eq!(called.as_deref(), Some(plugin.as_str()), "{label}");
        }
        self.host_settles();
        // With no TypeSafe key, heiko-goal's Resume and Keep going say
        // goals need the decider, in a dialog over the window. The person reads
        // it, and puts it away.
        let device = self.device(who);
        let dialog =
            device.read(|ws| ws.alert().map(|(title, _)| title.to_owned()));
        if let Some(title) = dialog {
            assert_eq!(
                (plugin.as_str(), title.as_str()),
                (heiko_luau_plugins::NAME, "Goals need the decider"),
                "{label} opened a dialog"
            );
            device
                .workspace
                .update(&mut device.cx, |ws, cx| ws.dismiss_alert(cx));
            device.cx.run_until_parked();
        }
    }

    /// A probe's section opens or closes, on the computer or a phone.
    #[rule(weight = 2)]
    fn toggle_section(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().max_value(PROBES.len() - 1));
        let who = self.who(&tc);
        let probe = PROBES[n];
        let open = self.device(who).read(|ws| {
            ws.synced()
                .ui_state
                .get(probe, &open_key("details"))
                .cloned()
        });
        let device = self.device(who);
        let Some(bounds) = device.bounds(&format!("section:{probe} details"))
        else {
            tc.event("the section was not drawn yet");
            return;
        };
        device.click(bounds);
        let now = device.read(|ws| {
            ws.synced()
                .ui_state
                .get(probe, &open_key("details"))
                .cloned()
        });
        assert_ne!(now, open, "the click on {probe}'s section changed nothing");
        self.host_settles();
    }

    /// A probe's draft is typed, on the computer or a phone.
    #[rule(weight = 2)]
    fn type_draft(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().max_value(PROBES.len() - 1));
        let who = self.who(&tc);
        let text: String =
            tc.draw(gs::from_regex("[a-c]{0,3}").fullmatch(true));
        let value = (!text.is_empty()).then(|| json!(text));
        let device = self.device(who);
        device.workspace.update(&mut device.cx, |ws, cx| {
            ws.set_plugin_ui(PROBES[n], draft_key("draft"), value, cx)
        });
        device.cx.run_until_parked();
        self.host_settles();
    }

    /// A goal is on the run, working, met or stopped, as heiko-goal's
    /// state and view (ADR 0050): a plugin heiko has draws its banner,
    /// with its own buttons.
    #[rule]
    fn set_goal(&mut self, tc: TestCase) {
        let fixture =
            tc.draw(gs::sampled_from(vec!["working", "met", "stopped"]));
        for body in heiko_demo::luau(heiko_luau_plugins::names::GOAL, fixture) {
            self.inbox.borrow_mut().push_back((
                None,
                WorkspaceEvent::PluginRecord {
                    run: main_run(),
                    plugin: heiko_luau_plugins::NAME.into(),
                    body,
                    class_a: None,
                },
                None,
            ));
        }
        self.host_settles();
    }

    /// An entry in a project's menu, over the sidebar's rows, is
    /// clicked on the computer: a probe's opens its page of that project
    /// and no other, and heiko's own "New run" a new run; nothing under
    /// the menu takes the click.
    #[rule(weight = 2)]
    fn project_menu_entry(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().max_value(PROBES.len()));
        let (selector, label) = match PROBES.get(n) {
            Some(probe) => (format!("link:{probe} notes"), *probe),
            None => ("menu-new".to_owned(), "heiko's New run"),
        };
        // The run's own project mostly, where the model's chats are.
        let mut listed = self.other_projects(Who::Computer);
        listed.extend(std::iter::repeat_n(REPO.into(), listed.len() + 1));
        let project = tc.draw(gs::sampled_from(listed).print_as_debug());
        let device = &mut self.computer;
        device.workspace.update(&mut device.cx, |ws, cx| {
            ws.choose_project(&project, cx);
            ws.toggle_project_menu(&project, cx)
        });
        device.cx.run_until_parked();
        let Some(bounds) = device.bounds(&selector) else {
            device
                .workspace
                .update(&mut device.cx, |ws, cx| ws.close_project_menu(cx));
            tc.event("the menu entry was not drawn");
            return;
        };
        device.click(bounds);
        let route = device.read(|ws| ws.route().clone());
        let opened = match PROBES.get(n) {
            Some(probe) => matches!(
                &route,
                Route::Plugin { plugin, page, params }
                    if plugin == probe
                        && page == "page"
                        && params.get("project").map(String::as_str)
                            == Some(project.as_str())
            ),
            None => route == Route::NewRun,
        };
        assert!(
            opened,
            "{label}'s entry on {project}'s menu opened {route:?}"
        );
        device.workspace.update(&mut device.cx, |ws, cx| {
            ws.close_project_menu(cx);
            ws.choose_project(&REPO.into(), cx);
        });
        device.open(Route::Run(main_run()));
        self.host_settles();
    }

    /// The person hides a project, gives one another name, removes a
    /// repository from one, or keeps a probe's settings for one project
    /// alone: on the computer, or on a phone, connected or not.
    #[rule(weight = 2)]
    fn person_changes_a_project(&mut self, tc: TestCase) {
        let who = self.who(&tc);
        let projects = self.other_projects(who);
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => {
                tc.assume(!projects.is_empty());
                let id = tc.draw(gs::sampled_from(projects).print_as_debug());
                tc.event("a project is hidden");
                let device = self.device(who);
                device
                    .workspace
                    .update(&mut device.cx, |ws, cx| ws.remove_project(&id, cx));
            }
            1 => {
                tc.assume(!projects.is_empty());
                let id = tc.draw(gs::sampled_from(projects).print_as_debug());
                self.news += 1;
                let name = format!("named {}", self.news);
                let device = self.device(who);
                device.workspace.update(&mut device.cx, |ws, cx| {
                    ws.rename_project(&id, &name, cx)
                });
            }
            2 => {
                let repos = self.other_repos(who);
                tc.assume(!repos.is_empty());
                let repo = tc.draw(gs::sampled_from(repos));
                let device = self.device(who);
                device
                    .workspace
                    .update(&mut device.cx, |ws, cx| ws.remove_repo(&repo, cx));
            }
            _ => {
                // The run's own project too: settings are a project's.
                let mut projects = projects;
                projects.push(REPO.into());
                let id = tc.draw(gs::sampled_from(projects).print_as_debug());
                let probe = tc.draw(gs::sampled_from(PROBES.to_vec()));
                self.news += 1;
                // They name the project they are kept for, or go.
                let settings = tc.draw(gs::booleans()).then(|| {
                    json!({ "project": id.as_str(), "n": self.news })
                });
                tc.event("a project's own settings are kept");
                let device = self.device(who);
                device.workspace.update(&mut device.cx, |ws, cx| {
                    let handle = ws.plugin_handle(probe);
                    match &settings {
                        Some(settings) => {
                            handle.save_settings_in(Some(id.as_str()), settings)
                        }
                        None => handle.drop_settings(id.as_str()),
                    }
                    ws.drain_plugin_requests(cx);
                });
            }
        }
        let device = self.device(who);
        device.cx.run_until_parked();
        self.host_settles();
    }

    /// The host has news of a project: a probe's host half a new note
    /// for one, a new repository in one, or one moved to another. Each
    /// is a new catalog.
    #[rule(weight = 2)]
    fn host_changes_projects(&mut self, tc: TestCase) {
        self.news += 1;
        let news = self.news;
        let ids: Vec<ProjectId> = self
            .host
            .catalog
            .projects
            .iter()
            .map(|project| project.id.clone())
            .collect();
        let to = tc.draw(gs::sampled_from(ids).print_as_debug());
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 | 1 => {
                let probe = tc.draw(gs::sampled_from(PROBES.to_vec()));
                tc.event("a probe has news of a project");
                self.host_lists(|catalog| {
                    let note = Note {
                        project: to.0.clone(),
                        n: news,
                    };
                    catalog
                        .project_mut(&to)
                        .expect("listed")
                        .plugins
                        .insert(probe.to_owned(), PluginValue::typed(note));
                });
            }
            2 => {
                tc.event("the host adds a repository");
                self.host_adds_repo(&to, &format!("added-{news}"));
            }
            _ => {
                // The run's own repository stays where the run is drawn.
                let repos: Vec<String> = self
                    .host
                    .catalog
                    .repos
                    .iter()
                    .filter(|repo| repo.name != REPO && !repo.hidden)
                    .map(|repo| repo.name.clone())
                    .collect();
                tc.assume(!repos.is_empty());
                let repo = tc.draw(gs::sampled_from(repos));
                let mut moved = false;
                self.host_lists(|catalog| {
                    moved = projects::host::move_repo(catalog, &repo, &to);
                });
                if moved {
                    tc.event("the host moves a repository");
                }
            }
        }
        self.host_settles();
    }

    /// A probe's page is opened, on the computer or a phone, and its
    /// button pressed; then the run again.
    #[rule]
    fn open_page(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().max_value(PROBES.len() - 1));
        let who = self.who(&tc);
        let probe = PROBES[n];
        let device = self.device(who);
        device.open(Route::Plugin {
            plugin: probe.into(),
            page: "page".into(),
            params: BTreeMap::new(),
        });
        if let Who::Phone(phone) = who {
            // The page is the computer's to build.
            self.host_settles();
            while self.deliver(phone, false) {}
            while self.deliver(phone, true) {}
        }
        let device = self.device(who);
        if let Some(bounds) =
            device.bounds(&format!("button:{probe} page mark"))
        {
            let before = acted().len();
            device.click(bounds);
            self.host_settles();
            if who == Who::Computer {
                let acted = acted();
                assert_eq!(
                    acted[before..]
                        .iter()
                        .map(|(plugin, action, _)| (
                            plugin.as_str(),
                            action.as_str()
                        ))
                        .collect::<Vec<_>>(),
                    [(probe, "mark")],
                );
            }
            if let Who::Phone(phone) = who {
                let called = self.calls[phone].borrow().last().cloned();
                assert_eq!(called.as_deref(), Some(probe), "the page's call");
            }
        } else {
            tc.event("the page was not drawn yet");
        }
        self.device(who).open(Route::Run(main_run()));
        self.host_settles();
    }

    /// The registry's plugins in another order, some left out, fill the
    /// slots: each slot that one plugin of them can fill is filled by
    /// it, whatever the order.
    #[rule]
    fn register_in_order(&mut self, tc: TestCase) {
        let hosted = &HOSTING.hosted;
        let mut picked: Vec<hosted::Hosted> = hosted
            .iter()
            .filter(|_| tc.draw(gs::weighted_booleans(0.8)))
            .cloned()
            .collect();
        // A random order: each picks a place among those left.
        let mut ordered = Vec::new();
        while !picked.is_empty() {
            let at =
                tc.draw(gs::integers::<usize>().max_value(picked.len() - 1));
            ordered.push(picked.remove(at));
        }
        // What each fills alone. `test.alpha` has two who can fill it,
        // and `heiko.forge` is heiko-luau-plugins' (heiko-github is a Luau
        // plugin, and so are the person's forges); together they fill each other slot with
        // the one who can, and those with the person's pick or the first
        // in its order.
        let mut alone: BTreeMap<&'static str, Option<String>> =
            slot_table(&Fills::default());
        for hosted in &ordered {
            let mut fills = Fills::default();
            hosted.plugin.fill(&hosted.state, &mut fills);
            for (slot, filler) in slot_table(&fills) {
                if let Some(filler) = filler
                    && slot != SLOTS[0].name()
                    && slot != heiko_ui_plugin::forge::FORGE.name()
                {
                    let before = alone.insert(slot, Some(filler));
                    assert_eq!(before, Some(None), "{slot} has two fillers");
                }
            }
        }
        let names: Vec<&str> =
            ordered.iter().map(|hosted| hosted.plugin.name()).collect();
        alone.insert(SLOTS[0].name(), alpha_filler(&names, &self.host.ui));
        // All of them fill every slot: heiko's own fillers, heiko-vcs-host
        // and heiko-luau-plugins-host, are among them.
        let all = slot_table(&hosted::fills(hosted));
        assert!(all.values().all(Option::is_some), "{all:?}");
        let mut fills = hosted::fills(&ordered);
        fills.picks_from(&self.host.ui);
        // The forge is heiko-luau-plugins' when it is there: heiko-github's
        // once the built-ins load, a stand-in's until then.
        let forge = fills
            .get(&heiko_ui_plugin::forge::FORGE)
            .map(|forge| forge.id().to_owned());
        if names.contains(&heiko_luau_plugins::NAME) {
            let id = forge
                .as_deref()
                .expect("heiko-luau-plugins fills heiko.forge");
            assert!(["github", "luau"].contains(&id), "the forge is {id}");
        }
        alone.insert(
            heiko_ui_plugin::forge::FORGE.name(),
            forge.filter(|_| names.contains(&heiko_luau_plugins::NAME)),
        );
        assert_eq!(
            slot_table(&fills),
            alone,
            "the slots are filled otherwise in the order {names:?}"
        );
    }

    /// The person picks another plugin to fill `test.alpha` on the
    /// Plugins screen, on the computer or a phone: that window shows it
    /// at once.
    #[rule(weight = 2)]
    fn pick_filler(&mut self, tc: TestCase) {
        let who = self.who(&tc);
        let slot = SLOTS[0].name();
        let device = self.device(who);
        let now = device.read(|ws| ws.slot_filler(slot).map(str::to_owned));
        let plugin = ALPHA_ORDER
            .into_iter()
            .find(|plugin| Some(*plugin) != now.as_deref())
            .expect("two can fill it");
        device.open(Route::Plugins);
        let Some(bounds) = device.bounds(&format!("slot:{slot}:{plugin}"))
        else {
            tc.event("the slot's row was not drawn yet");
            self.device(who).open(Route::Run(main_run()));
            return;
        };
        device.click(bounds);
        let filler = device.read(|ws| ws.slot_filler(slot).map(str::to_owned));
        assert_eq!(filler.as_deref(), Some(plugin), "the pick shows here");
        device.open(Route::Run(main_run()));
        self.host_settles();
    }

    /// One message crosses the network, one way or the other.
    #[rule(weight = 4)]
    fn one_arrives(&mut self, tc: TestCase) {
        let phone =
            tc.draw(gs::integers::<usize>().max_value(self.phones.len() - 1));
        let down: bool = tc.draw(gs::booleans());
        if !self.deliver(phone, down) {
            tc.event("nothing was on its way");
        }
    }

    /// A phone's connection drops: what was on its way is lost.
    #[rule]
    fn phone_drops(&mut self, tc: TestCase) {
        let phone =
            tc.draw(gs::integers::<usize>().max_value(self.phones.len() - 1));
        if !self.wire.borrow_mut().drop_phone(phone) {
            tc.event("the phone was not connected");
            return;
        }
        // Its only connection closed: the server says it left, and the
        // phone server drops what the computer built for it.
        let computer = &mut self.computer;
        computer.workspace.update(&mut computer.cx, |ws, _| {
            ws.forget_phone(&format!("phone-{phone}"))
        });
    }

    /// A phone that dropped connects again, from the last message it
    /// had.
    #[rule]
    fn phone_comes_back(&mut self, tc: TestCase) {
        let phone =
            tc.draw(gs::integers::<usize>().max_value(self.phones.len() - 1));
        if self.wire.borrow().links[phone].conn.is_some() {
            tc.event("the phone was connected");
            return;
        }
        self.connect(phone);
    }

    /// The computer answers a phone that needs everything.
    #[rule]
    fn snapshot_sent(&mut self, tc: TestCase) {
        let phone =
            tc.draw(gs::integers::<usize>().max_value(self.phones.len() - 1));
        if !self.wire.borrow().links[phone].waiting {
            tc.event("the phone needed no snapshot");
            return;
        }
        self.send_snapshot(phone);
    }

    /// heiko on the computer quits and starts again.
    #[rule]
    fn restart(&mut self, _tc: TestCase) {
        self.restart_computer();
    }

    /// Everything arrives: every phone shows what the computer shows,
    /// draws what the computer builds for it, and the run counts every
    /// click.
    #[rule(weight = 2)]
    fn all_arrive(&mut self, _tc: TestCase) {
        self.settle();
        let computer = self.computer.synced();
        for phone in 0..self.phones.len() {
            let theirs = self.phones[phone].synced();
            assert_synced(&format!("phone {phone}"), &computer, &theirs);
            let slot = SLOTS[0].name();
            let (ours, their) = (
                self.computer
                    .read(|ws| ws.slot_filler(slot).map(str::to_owned)),
                self.phones[phone]
                    .read(|ws| ws.slot_filler(slot).map(str::to_owned)),
            );
            assert_eq!(their, ours, "phone {phone}'s filler of {slot}");
            let layout = self.phones[phone].read(Workspace::view_layout);
            self.phones[phone].read(assert_projects_hold);
            for place in self.places() {
                let built = self.built(&place, layout);
                let drawn = Self::drawn(&mut self.phones[phone], &place);
                assert_eq!(
                    drawn, built,
                    "phone {phone} draws {place:?} otherwise than the \
                     computer builds it"
                );
            }
        }
        self.assert_bumps_counted();
    }

    /// The computer shows the UI state the host saved, and what the host
    /// stored and saved is what it shows: a restart now would change
    /// nothing.
    /// `test.alpha` is filled by the person's pick, else by the first in
    /// its declared order, whatever the registration order: on the host
    /// and as the computer shows it.
    #[invariant(always_run)]
    fn the_pick_or_the_order_fills_a_slot(&mut self, _tc: TestCase) {
        let slot = SLOTS[0].name();
        let want = alpha_filler(&ALPHA_ORDER, &self.host.ui);
        assert_eq!(self.host.slots.filler(slot), want, "the host's filler");
        let shown = self
            .computer
            .read(|ws| ws.slot_filler(slot).map(str::to_owned));
        assert_eq!(shown, want, "the computer's Plugins screen");
    }

    /// The computer builds views only for the phones connected now.
    #[invariant(always_run)]
    fn views_are_built_for_phones_there(&mut self, _tc: TestCase) {
        let there: Vec<String> = (0..self.phones.len())
            .filter(|phone| self.wire.borrow().links[*phone].conn.is_some())
            .map(|phone| format!("phone-{phone}"))
            .collect();
        for (key, by) in self.computer.read(Workspace::asked_views) {
            for device in by {
                assert!(
                    there.contains(&device),
                    "{device} is gone, and {key:?} is still built for it"
                );
            }
        }
    }

    #[invariant(always_run)]
    fn a_restart_changes_nothing(&mut self, _tc: TestCase) {
        let shown = self.computer.synced();
        let saved: UiState = serde_json::from_str(&self.host.saved).unwrap();
        assert_eq!(saved, self.host.ui, "what the host saved reads back");
        assert_eq!(shown.ui_state, saved, "the computer's UI state");
        assert_eq!(
            shown.runs,
            runs_from(
                &self.host.records,
                &self.host.others,
                &self.host.added
            ),
            "the run, folded again from what was stored"
        );
        let bytes = heiko_crdt::canonical::encode_wire(&shown).unwrap();
        assert_eq!(
            heiko_crdt::canonical::decode::<Synced>(&bytes).unwrap(),
            shown
        );
    }

    /// Each plugin's part of a place is what it draws there alone; what
    /// the computer builds for its own window is what it draws; and each
    /// sidebar entry opens its own plugin's page.
    #[invariant(always_run)]
    fn plugins_compose(&mut self, _tc: TestCase) {
        let layout = self.computer.read(Workspace::view_layout);
        for place in &self.places() {
            let whole = Self::drawn(&mut self.computer, place);
            for plugin in plugins::registry().plugins() {
                let part: Vec<heiko_ui_plugin::wire::WireOut> = whole
                    .iter()
                    .filter(|(by, _)| by == plugin.name())
                    .map(|(_, out)| out.clone())
                    .collect();
                assert_eq!(
                    part,
                    Self::drawn_alone(&mut self.computer, place, plugin.name()),
                    "{}'s part of {place:?}",
                    plugin.name()
                );
            }
            assert_eq!(
                self.built(place, layout),
                whole,
                "the computer builds {place:?} otherwise than it draws it"
            );
        }
        let mut devices: Vec<&mut Device> = vec![&mut self.computer];
        devices.extend(self.phones.iter_mut());
        for device in devices {
            let entries: Vec<(&'static str, NavEntry)> = device.read(|ws| {
                ws.contributions_named(points::SIDEBAR, |_| Some(&AtApp))
            });
            for (plugin, entry) in entries {
                let route = device.read(|ws| ws.link_route(&entry.to, None));
                assert!(
                    matches!(
                        &route,
                        Some(Route::Plugin { plugin: to, .. }) if to == plugin
                    ),
                    "{plugin}'s entry {:?} opens {route:?}",
                    entry.label
                );
            }
        }
    }

    /// A plugin's data and settings for a project are that project's:
    /// in what the host lists and on every device, whatever arrived; a
    /// probe draws on each project's menu the note the host has for
    /// that project, and none of another; and on every device every
    /// repository is in one project, whose runs are its repositories'.
    #[invariant(always_run)]
    fn a_plugin_s_data_stays_in_its_project(&mut self, _tc: TestCase) {
        assert_data_stays_home(&self.host.catalog, &PROBES);
        self.computer
            .read(|ws| assert_data_stays_home(ws.catalog(), &PROBES));
        self.computer.read(assert_projects_hold);
        for phone in &mut self.phones {
            phone.read(|ws| assert_data_stays_home(ws.catalog(), &PROBES));
            phone.read(assert_projects_hold);
        }
        let projects = self.host.catalog.projects.clone();
        let hidden: Vec<ProjectId> = self.computer.read(|ws| {
            let hidden = ws.catalog().projects.iter().filter(|p| p.hidden);
            hidden.map(|project| project.id.clone()).collect()
        });
        for project in &projects {
            let place = Place::ProjectMenu(project.id.clone());
            for probe in PROBES {
                let kept: Note = project.plugins[probe].get::<Note>().clone();
                assert_eq!(kept.project, project.id.as_str());
                // A hidden project's data is not a view's to draw: its
                // menu shows no note, and still none of another's.
                let note = if hidden.contains(&project.id) {
                    Note::default()
                } else {
                    kept
                };
                let drawn = Self::drawn_alone(&mut self.computer, &place, probe);
                let drawn = serde_json::to_string(&drawn).unwrap();
                assert!(
                    drawn.contains(&note_line(probe, &note)),
                    "{probe} draws {drawn} on {}'s menu, not {note:?}",
                    project.name
                );
                for other in &projects {
                    assert!(
                        other.id == project.id
                            || !drawn.contains(&format!("[{}]", other.id)),
                        "{probe} draws {}'s note on {}'s menu: {drawn}",
                        other.name,
                        project.name
                    );
                }
            }
        }
        // The settings a project keeps are the ones kept for it, on the
        // computer as the host has them.
        let kept = self
            .computer
            .read(|ws| ws.catalog().project_plugin_settings.clone());
        assert_eq!(kept, self.host.catalog.project_plugin_settings);
    }

    /// The probes' buttons over the run, where a window draws them, lie
    /// inside it, and are as wide as what they say, not as the column
    /// they are in.
    #[invariant(always_run)]
    fn buttons_are_drawn_whole(&mut self, _tc: TestCase) {
        let mut devices: Vec<(&str, &mut Device)> =
            vec![("the computer", &mut self.computer)];
        devices.extend(self.phones.iter_mut().map(|phone| ("a phone", phone)));
        for (who, device) in devices {
            if device.read(|ws| ws.route().clone()) != Route::Run(main_run()) {
                continue;
            }
            let window = device.read(|ws| f32::from(ws.screen_width()));
            // Draw the window once per device instead of six times (2 per probe).
            device.draw();
            for probe in PROBES {
                let (Some(mark), Some(section)) = (
                    device.bounds_drawn(&format!("button:{probe} mark")),
                    device.bounds_drawn(&format!("section:{probe} details")),
                ) else {
                    continue;
                };
                assert!(
                    f32::from(mark.left()) >= 0.
                        && f32::from(mark.right()) <= window + 0.5,
                    "on {who}, {probe}'s button runs out of the window: \
                     {mark:?} in {window}"
                );
                assert!(
                    mark.size.width < section.size.width * 0.5,
                    "on {who}, {probe}'s button is stretched across its \
                     column: {mark:?}, the section's {section:?}"
                );
            }
        }
    }
}

#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn plugins_build_the_same_screen_on_every_device(tc: TestCase) {
    let phones = tc.draw(gs::integers().min_value(1).max_value(2));
    let world = projects::world(&tc, 3, 1);
    hegel::stateful::machine(Heiko::new(phones, &world))
        .steps(20)
        .run(tc);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn plugins_build_the_same_screen_on_every_device_nightly(tc: TestCase) {
    let phones = tc.draw(gs::integers().min_value(1).max_value(2));
    let world = projects::world(&tc, 3, 1);
    hegel::stateful::machine(Heiko::new(phones, &world))
        .steps(40)
        .run(tc);
}

/// A plugin that can fill `probe-a`'s slot too, registered after it and
/// first in the slot's order.
struct Rival;

impl UiPlugin for Rival {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "rival"
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new().fills(&[SLOTS[0].name()])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

struct RivalHost;

impl HostHalf for RivalHost {
    type Plugin = Rival;
    type Host = Kept;

    async fn agent_plugins(
        &self,
        _host: &Kept,
        _run: &RunCtx,
        _settings: &(),
    ) -> anyhow::Result<Vec<Box<dyn heiko_agent::plugin::Plugin>>> {
        Ok(Vec::new())
    }

    async fn catalog(
        &self,
        _host: &Kept,
        _cx: &HostCx,
        _settings: &(),
    ) -> PluginInfo {
        PluginInfo::default()
    }

    fn fill(&self, _host: &Kept, fills: &mut Fills) {
        fills.fill(&SLOTS[0], Arc::new(Filler("rival")) as Arc<dyn Probed>);
    }
}

/// Two plugins that can both fill a slot: the slot's declared order
/// picks the first, not the order they were registered in, until the
/// person picks the other, which then fills it in any order (ADR 0045).
#[test]
fn a_slot_two_plugins_can_fill_does_not_follow_the_order() {
    let hosting = &*HOSTING;
    let named = |name: &str| {
        hosting
            .hosted
            .iter()
            .find(|hosted| hosted.plugin.name() == name)
            .unwrap()
            .clone()
    };
    let (probe, rival) = (named(PROBES[0]), named("rival"));
    let filler = |hosted: &[hosted::Hosted], pick: Option<&str>| {
        let mut fills = hosted::fills(hosted);
        fills.pick(SLOTS[0].name(), pick);
        slot_table(&fills)[SLOTS[0].name()].clone()
    };
    for pick in [None, Some(PROBES[0]), Some("rival")] {
        let want = pick.unwrap_or("rival");
        assert_eq!(
            filler(&[probe.clone(), rival.clone()], pick).as_deref(),
            Some(want)
        );
        assert_eq!(
            filler(&[rival.clone(), probe.clone()], pick).as_deref(),
            Some(want)
        );
    }
}

/// The case the model found: the host adds a repository to the project
/// a phone's run is in, and the phone stays at its run, so the button
/// it presses there is that run's and the run counts it.
#[test]
fn a_repository_added_to_the_run_s_project_leaves_a_phone_at_its_run() {
    let world = World {
        catalog: Catalog::default(),
        runs: Vec::new(),
    };
    let mut heiko = Heiko::new(1, &world);
    heiko.host_adds_repo(&ProjectId::from(REPO), "added-1");
    heiko.settle();
    let at = heiko.phones[0].read(|ws| ws.route().clone());
    assert_eq!(at, Route::Run(main_run()), "the phone left its run");
    assert!(heiko.bump(PROBES[0], Who::Phone(0)), "the button is drawn");
    heiko.settle();
    heiko.assert_bumps_counted();
}
