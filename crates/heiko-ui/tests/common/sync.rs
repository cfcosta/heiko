//! One heiko, its computer's window and phones (decision 0013), in
//! process: what the sync models share.
//!
//! The computer runs the real host, with a model that answers only when
//! the test says so, so runs stay live as long as the test wants. The
//! phones reach it through the real feed and the real encoding: what
//! the network would do is the test's to pick, message by message,
//! including dropping a phone and bringing it back, and closing heiko and
//! starting it again on what it left on disk.

#![allow(dead_code, reason = "each model that includes this uses a part of it")]
#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    cell::RefCell,
    collections::VecDeque,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{FutureExt as _, StreamExt as _, future::BoxFuture, stream};
use gpui::{Entity, TestAppContext, VisualTestContext};
use hegel::{TestCase, generators as gs};
use heiko_agent::{agent::Agent, event::RunEvent, tool::RunId};
use heiko_ai::{
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{Message, Timestamp},
    responses::request::Settings,
};
use heiko_remote::{
    Down,
    FeedCursor,
    Up,
    feed::{Feed, Joined},
    outbox::Outbox,
};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
    mirror,
};
use heiko_ui_plugin::ProjectId;
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::Catalog,
    class_a::PersistedClassA,
    phones::PhoneUp,
    remote,
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::Synced,
};
use heiko_vcs_host::{Checkout, CheckoutRepo, Identity};
use serde_json::Value;
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

use crate::common::{
    LuauSettings as _,
    projects::{self, assert_projects_hold},
};

/// The models people show, hide and pick: the plan's.
pub fn models() -> Vec<String> {
    let offered = heiko_ai::model::plan_models();
    offered
        .iter()
        .take(3)
        .map(|model| model.id.clone())
        .collect()
}

/// The repositories the host lists when a model asks for no layout of
/// its own: a project each.
pub const REPOS: [&str; 2] = ["repo", "other"];

/// The projects the host lists as it first starts, each with its
/// repositories by name, the home first (ADR 0075). The first project's
/// home is `repo`, where the models' first chats are.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout(pub Vec<Vec<String>>);

impl Default for Layout {
    /// Two projects of one repository each.
    fn default() -> Self {
        Self(REPOS.iter().map(|repo| vec![(*repo).to_owned()]).collect())
    }
}

impl Layout {
    /// Every repository, in the projects' order.
    pub fn repos(&self) -> impl Iterator<Item = &String> {
        self.0.iter().flatten()
    }
}

/// Two or three projects, each of one to three repositories: at most
/// five repositories in all, since each is a real checkout with a main
/// chat of its own.
pub fn layout(tc: &TestCase) -> Layout {
    const HOMES: [&str; 3] = ["repo", "other", "third"];
    let projects = tc.draw(gs::integers::<usize>().min_value(2).max_value(3));
    let mut left = 5 - projects;
    let layout = HOMES[..projects]
        .iter()
        .map(|home| {
            let more = tc.draw(gs::integers::<usize>().max_value(left.min(2)));
            left -= more;
            std::iter::once((*home).to_owned())
                .chain(["b", "c"][..more].iter().map(|n| format!("{home}-{n}")))
                .collect()
        })
        .collect();
    Layout(layout)
}
/// How long the host has to settle before the test fails.
pub const SETTLE: Duration = Duration::from_secs(30);

/// What the model answers a request with.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// It is done: the turn ends, and so does the run.
    Text,
    /// It writes `content` to `path`: the chat has changes to land.
    Write { path: String, content: String },
    /// It hands `task` to a sub-agent, which only a main chat can, and
    /// goes on without waiting for it.
    Delegate { task: String },
    /// It calls the tool `name` with `args`.
    Tool { name: String, args: Value },
}

/// A request waiting for the model: the first message of its run's
/// conversation, and where its answer goes.
type Waiting = (String, oneshot::Sender<Reply>);

/// A model that answers each request only when [`Gate::answer`] says,
/// and with what it says.
#[derive(Clone, Default)]
pub struct Gate {
    model: ScriptedModel,
    /// Each request waiting, with the first message of its run's
    /// conversation.
    waiting: Arc<Mutex<Vec<Waiting>>>,
    /// Held while a reply is scripted and taken: the scripted model
    /// keeps one queue of turns for every session, so two runs answered
    /// at once, on two threads, could each take the other's.
    script: Arc<Mutex<()>>,
    /// Sessions open: one per run going on.
    pub sessions: Arc<AtomicUsize>,
    /// Every message of the person's role the model was sent, once each:
    /// what it heard.
    pub heard: Arc<Mutex<Vec<String>>>,
}

impl Gate {
    /// The requests still waiting: a cancelled run's went away.
    pub fn waiting(&self) -> usize {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.retain(|(_, answer)| !answer.is_closed());
        waiting.len()
    }

    /// Answers the `n`th waiting request with `reply`.
    pub fn answer(&self, n: usize, reply: Reply) {
        let (_, answer) = self.waiting.lock().unwrap().remove(n);
        let _ = answer.send(reply);
    }

    /// Answers the request of the run whose conversation starts with a
    /// message holding `mark`, if one waits.
    pub fn answer_for(&self, mark: &str, reply: Reply) -> bool {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.retain(|(_, answer)| !answer.is_closed());
        let Some(at) =
            waiting.iter().position(|(first, _)| first.contains(mark))
        else {
            return false;
        };
        let (_, answer) = waiting.remove(at);
        answer.send(reply).is_ok()
    }

    /// Whether the run marked `mark` waits for the model.
    pub fn waits_for(&self, mark: &str) -> bool {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.retain(|(_, answer)| !answer.is_closed());
        waiting.iter().any(|(first, _)| first.contains(mark))
    }

    /// Drops all waiting model requests so cancelled or tearing-down runs
    /// unblock immediately.
    pub fn release_all(&self) {
        self.waiting.lock().unwrap().clear();
    }
}

impl Llm for Gate {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        // A plugin's side request, such as a commit message, has no
        // tools; a run's turns always do. Side requests are answered at
        // once: the test steers runs, not what plugins ask on the side.
        let side = settings.tools.is_empty();
        let (gate, open) = (self.clone(), self.model.open(settings));
        if !side {
            gate.sessions.fetch_add(1, Ordering::SeqCst);
        }
        async move {
            let inner = Arc::new(Mutex::new(open.await?));
            let settings = inner.lock().unwrap().settings().clone();
            let session = GatedSession {
                gate,
                inner,
                settings,
                side,
            };
            Ok(Box::new(session) as Box<dyn LlmSession>)
        }
        .boxed()
    }
}

struct GatedSession {
    gate: Gate,
    /// The scripted session, answered once the test says how.
    inner: Arc<Mutex<Box<dyn LlmSession>>>,
    /// Its settings, as the inner session has them.
    settings: Settings,
    /// A plugin's side request, answered at once.
    side: bool,
}

impl Drop for GatedSession {
    fn drop(&mut self) {
        if !self.side {
            self.gate.sessions.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl LlmSession for GatedSession {
    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn set_reasoning(
        &mut self,
        effort: Option<heiko_ai::responses::request::ReasoningEffort>,
    ) {
        self.settings.reasoning = effort;
        self.inner.lock().unwrap().set_reasoning(effort);
    }

    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream {
        if self.side {
            let _script = self.gate.script.lock().unwrap();
            let _ = self.gate.model.clone().turn(|turn| turn.text("Notes."));
            return self.inner.lock().unwrap().respond(transcript, timestamp);
        }
        {
            let mut heard = self.gate.heard.lock().unwrap();
            for message in transcript {
                if let Message::User(user) = message {
                    let text = user.content.text();
                    if !heard.contains(&text) {
                        heard.push(text);
                    }
                }
            }
        }
        let (answer, answered) = oneshot::channel();
        let first = transcript
            .iter()
            .find_map(|message| match message {
                Message::User(user) => Some(user.content.text()),
                _ => None,
            })
            .unwrap_or_default();
        self.gate.waiting.lock().unwrap().push((first, answer));
        let declared: Vec<String> = self
            .settings
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        let (model, inner, transcript, script) = (
            self.gate.model.clone(),
            self.inner.clone(),
            transcript.to_vec(),
            self.gate.script.clone(),
        );
        // The turn is scripted once the test answers, as it answers.
        let reply = async move {
            let reply = answered.await.unwrap_or(Reply::Text);
            let _script = script.lock().unwrap();
            let _ = model.turn(|turn| match reply {
                Reply::Text => turn.text("Done."),
                Reply::Write { path, content } => turn.tool_call(
                    "write",
                    serde_json::json!({ "path": path, "content": content }),
                ),
                Reply::Delegate { task } => {
                    turn.tool_call("spawn", serde_json::json!({ "task": task }))
                }
                Reply::Tool { name, args } => {
                    if declared.iter().any(|tool| tool == &name) {
                        turn.tool_call(&name, args)
                    } else {
                        turn.tool_call(
                            "codemode",
                            crate::common::script_call(&name, &args),
                        )
                    }
                }
            });
            inner.lock().unwrap().respond(&transcript, timestamp)
        };
        stream::once(reply).flatten().boxed()
    }
}

/// A phone's end of the network.
pub struct Link {
    /// App-private directory persisting this phone's durable `Outbox` and
    /// Class A CRDT state (`outbox.cbor`, `class_a.cbor`), matching
    /// `heiko-ui-remote::remote`.
    pub dir: tempfile::TempDir,
    /// Optional simulated wall clock (nanoseconds) set by `restart_phone` to
    /// test HLC monotonicity across backwards clock jumps.
    pub clock: Option<u64>,
    /// Its connection, while it has one.
    pub conn: Option<u32>,
    /// What the computer sent that has not arrived, answers included.
    pub down: VecDeque<Down>,
    /// What the phone sent on its connection that has not arrived.
    pub up: VecDeque<Up>,
    /// What the person asked on the phone that the computer has not
    /// taken, as `remote` keeps it.
    pub outbox: Outbox,
    /// The last request the computer took from it, as the server
    /// keeps it: saved with the paired devices, so it outlives a
    /// restart of the computer.
    pub taken: Option<u64>,
    /// The last request the computer took from it, as it came: what a
    /// network that repeats would bring again.
    pub last_taken: Option<(u64, heiko_remote::Payload)>,
    /// The last message's cursor it applied.
    pub last: Option<FeedCursor>,
    /// It needs a snapshot the computer has not sent.
    pub waiting: bool,
}

impl Link {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::load(dir.path());
        Self {
            dir,
            clock: None,
            conn: None,
            down: VecDeque::new(),
            up: VecDeque::new(),
            outbox,
            taken: None,
            last_taken: None,
            last: None,
            waiting: false,
        }
    }
}

/// The network between the computer and its phones.
pub struct Wire {
    pub feed: Feed<u32>,
    pub links: Vec<Link>,
    next_conn: u32,
}

impl Wire {
    pub fn broadcast(&mut self, body: heiko_remote::Payload) {
        let (down, to) = self.feed.broadcast(body);
        for link in &mut self.links {
            if link.conn.is_some_and(|conn| to.contains(&conn)) {
                link.down.push_back(down.clone());
            }
        }
    }

    pub fn connect(&mut self, phone: usize) {
        let conn = self.next_conn;
        self.next_conn += 1;
        let link = &mut self.links[phone];
        link.conn = Some(conn);
        match self.feed.join(conn, link.last) {
            Joined::Replay(missed) => link.down.extend(missed),
            Joined::NeedSnapshot => link.waiting = true,
        }
        // What the computer did not take yet goes again, in order.
        let pending: Vec<Up> = link.outbox.pending().collect();
        link.up.extend(pending);
    }

    /// `phone`'s connection drops: what was on its way is lost, both
    /// ways, answers included; its outbox keeps what was not taken.
    /// Returns whether it was connected.
    pub fn drop_phone(&mut self, phone: usize) -> bool {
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

    pub fn settled(&self) -> bool {
        self.links.iter().all(|link| {
            link.conn.is_some()
                && link.down.is_empty()
                && link.up.is_empty()
                && link.outbox.is_empty()
                && !link.waiting
        })
    }
}

pub struct Device {
    pub workspace: Entity<Workspace>,
    pub cx: VisualTestContext,
}

impl Device {
    pub fn synced(&mut self) -> Synced {
        self.workspace.read_with(&self.cx, |ws, _| ws.synced())
    }

    pub fn runs(&mut self) -> Vec<RunView> {
        self.workspace
            .read_with(&self.cx, |ws, _| ws.runs().to_vec())
    }
}

/// Who acts: the computer, or a phone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Who {
    Computer,
    Phone(usize),
}

/// Where the host keeps what it keeps: its store in memory, or on disk
/// beside everything else, so heiko can close and start again on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Keep {
    Memory,
    Disk,
}

/// What outlives the computer's host: its directory (the store, the
/// repository list, the UI state, the models' settings) and the
/// repositories' checkouts.
struct Disk {
    dir: PathBuf,
    keep: Keep,
    layout: Layout,
    /// Removes `dir` once the test is done with it.
    _temp: tempfile::TempDir,
}

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_all(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

/// Template containing a pre-built 1-commit `clone` and imported `checkout`,
/// created once per test binary and copied into each case's isolated tempdir.
fn seed_repo_template() -> &'static Path {
    static TEMPLATE: std::sync::OnceLock<tempfile::TempDir> =
        std::sync::OnceLock::new();
    TEMPLATE
        .get_or_init(|| {
            let root = tempfile::tempdir().unwrap();
            new_checkout(&root.path().join("clone"));
            root
        })
        .path()
}

impl Disk {
    fn new(keep: Keep, layout: Layout) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let template = seed_repo_template();
        for repo in layout.repos() {
            copy_dir_all(template, &dir.join(repo));
        }
        Self {
            dir,
            keep,
            layout,
            _temp: temp,
        }
    }

    /// A host started on what is on disk, as heiko starts.
    fn start(&self, gate: &Gate) -> (Host, UnboundedReceiver<RunEvent>) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .enable_all()
            .build()
            .unwrap();
        let dir = &self.dir;
        let store = match self.keep {
            Keep::Memory => runtime.block_on(heiko_store_sqlite::memory()),
            Keep::Disk => {
                runtime.block_on(heiko_store_sqlite::open(dir.join("runs.db")))
            }
        }
        .unwrap();
        // heiko keeps the main chats of repositories from GitHub across
        // starts, as these stand for.
        let list = dir.join("projects.json");
        let first = !list.exists();
        if let Ok(text) = std::fs::read_to_string(&list) {
            let mut saved: Value = serde_json::from_str(&text).unwrap();
            for repo in saved["repos"].as_array_mut().into_iter().flatten() {
                repo["forge"] = serde_json::json!("owner/repo");
            }
            std::fs::write(&list, saved.to_string()).unwrap();
        }
        let config = HostConfig {
            credentials: Credentials::new(dir.join("config")),
            model: Some("gpt-6-luna".into()),
            store: dir.join("unused.db"),
            repos: dir.join("repos"),
            settings: dir.join("models.json"),
            project_list: list,
            home: Some(dir.join("home")),
            services: Default::default(),
        };
        let agent = Agent::new(gate.clone()).name("coder");
        heiko::install();
        let (host, events) =
            Host::with_agent_no_jobs(runtime, agent, store, config);
        // Memory's pass after each run asks the model once more: these
        // scripts answer only the requests they write.
        let host = host.with_luau_settings(
            heiko_luau_plugins::names::MEMORY,
            serde_json::json!({ "after_each_run": false }),
        );
        // Forecasts start at once: no person's burst of changes to wait
        // out.
        let host = host.with_forecast_wait(Duration::from_millis(1));
        let host = self.layout.repos().fold(host, |host, repo| {
            let checkout = CheckoutRepo::open(
                dir.join(repo).join("checkout"),
                Identity::default(),
            )
            .map(Checkout::from)
            .unwrap();
            host.with_repository(
                repo,
                Arc::new(heiko_vcs_host::JjRepository::new(
                    checkout,
                    Identity::default(),
                )),
            )
        });
        // Each repository is listed as a project of its own: the first
        // time, the others of a project join its home. Later starts
        // find them where the person and the host left them.
        if first {
            for project in &self.layout.0 {
                let home = host.project_of(&project[0]).expect("listed");
                for repo in &project[1..] {
                    host.block_on(host.move_repo(repo, &home)).unwrap();
                }
            }
        }
        (host, events)
    }
}

/// A repository at `clone` with one commit, imported beside it as
/// `checkout`.
fn new_checkout(clone: &Path) {
    std::fs::create_dir_all(clone).unwrap();
    git(clone, &["init", "--quiet"]);
    git(
        clone,
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    CheckoutRepo::import(
        clone.to_str().unwrap(),
        clone.with_file_name("checkout"),
        Identity::default(),
    )
    .unwrap();
}

/// The computer, its phones and the network between them.
pub struct Net {
    /// The computer's host, to ask whether it is still at work.
    pub host: Arc<Host>,
    /// Keeps the app the windows are in.
    pub app: TestAppContext,
    pub computer: Device,
    pub phones: Vec<Device>,
    pub wire: Rc<RefCell<Wire>>,
    pub gate: Gate,
    disk: Disk,
    /// How many times the computer started again.
    pub restarts: u64,
    /// The top-level chat [`Net::main_of`] gave for each repository.
    mains: std::collections::HashMap<String, RunId>,
    /// How many top-level runs were asked for: new runs that reached the
    /// computer from any device, and chats [`Net::main_of`] made. heiko
    /// makes none of its own ([`Net::assert_no_run_nobody_asked_for`]).
    asked_top_level: Rc<std::cell::Cell<usize>>,
}

impl Drop for Net {
    fn drop(&mut self) {
        // Cancel attached host loops, live runs, and pending model requests,
        // then remove GPUI windows so `Arc<Host>` (and its Tokio runtime +
        // SQLite threads) tears down cleanly before the next Hegel case starts.
        self.host.cancel_all();
        self.host.detach();
        self.gate.release_all();
        for phone in &mut self.phones {
            phone.cx.update(|window, _| window.remove_window());
            phone.cx.run_until_parked();
        }
        self.computer.cx.update(|window, _| window.remove_window());
        self.computer.cx.run_until_parked();
        let deadline = Instant::now() + Duration::from_secs(2);
        while (Arc::strong_count(&self.host) > 1
            || self.gate.sessions.load(Ordering::SeqCst) > 0
            || self.host.busy())
            && Instant::now() < deadline
        {
            self.gate.release_all();
            self.computer.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The feed's first number for the computer's `start`th start: a new
/// server's numbers come after any the last one sent, as its clock
/// makes them.
fn feed(start: u64) -> Feed<u32> {
    Feed::new(1_000 + start * 1_000_000)
}

impl Net {
    /// Two projects of one repository each.
    pub fn new(phones: usize, keep: Keep) -> Self {
        Self::in_layout(phones, keep, Layout::default())
    }

    /// The host lists `layout`'s projects.
    pub fn in_layout(phones: usize, keep: Keep, layout: Layout) -> Self {
        let app = TestAppContext::single();
        app.executor().allow_parking();
        app.update(heiko_ui_remote::init);
        let gate = Gate::default();
        let disk = Disk::new(keep, layout);
        let wire = Rc::new(RefCell::new(Wire {
            feed: feed(0),
            links: (0..phones).map(|_| Link::new()).collect(),
            next_conn: 0,
        }));
        let asked_top_level = Rc::new(std::cell::Cell::new(0));
        let (host, computer) =
            computer(&app, &disk, &gate, &wire, &asked_top_level);
        let phones = (0..phones)
            .map(|phone| self::phone(&app, &wire, phone))
            .collect();
        let mut net = Self {
            host,
            app,
            computer,
            phones,
            wire,
            gate,
            disk,
            restarts: 0,
            mains: std::collections::HashMap::new(),
            asked_top_level,
        };
        net.settle();
        net
    }

    /// Where the computer keeps what outlives it.
    pub fn dir(&self) -> &Path {
        &self.disk.dir
    }

    pub fn device(&mut self, who: Who) -> &mut Device {
        match who {
            Who::Computer => &mut self.computer,
            Who::Phone(phone) => &mut self.phones[phone],
        }
    }

    /// Someone who can act: the computer, or a phone, connected or not;
    /// a phone `phone_weight` of the time.
    pub fn who(&self, tc: &TestCase, phone_weight: f64) -> Who {
        if !tc.draw(gs::weighted_booleans(phone_weight)) {
            return Who::Computer;
        }
        // Connected or not: what it asks goes once it reaches the
        // computer.
        let last = self.phones.len() - 1;
        Who::Phone(tc.draw(gs::integers().min_value(0).max_value(last)))
    }

    /// Runs the computer until its host has nothing left to do: every
    /// run it shows going on waits for the model, and nothing changes a
    /// while.
    pub fn host_settles(&mut self) {
        let deadline = Instant::now() + SETTLE;
        let mut last = None;
        let mut still = 0;
        // What kept it from settling, last seen: said if it never does.
        let mut unsettled = String::new();
        while still < 2 {
            assert!(
                Instant::now() < deadline,
                "the host never settled: {unsettled}"
            );
            self.computer.cx.run_until_parked();
            let synced = self.computer.synced();
            // Every live run, sub-agents included, waits for the model:
            // nothing waits for a sub-agent (ADR 0026).
            let live = synced
                .runs
                .iter()
                .filter(|run| run.status.is_live())
                .count();
            let sessions = self.gate.sessions.load(Ordering::SeqCst);
            let idle = sessions == live
                && self.gate.waiting() == live
                && !self.host.busy()
                && !self.host.catalog_pending();
            unsettled = format!(
                "{live} runs live, {sessions} model sessions, {} waiting \
                 for the model, host busy: {}, catalog pending: {}",
                self.gate.waiting(),
                self.host.busy(),
                self.host.catalog_pending(),
            );
            let now =
                (synced, self.wire.borrow().feed.seq(), self.gate.waiting());
            // The host builds its catalog on its own, outside its
            // counted work: the window waits for the models' settings it
            // would build one with now.
            if idle
                && still == 1
                && self.host.model_settings() != now.0.catalog.models.settings
            {
                still = 0;
                last = None;
                std::thread::sleep(Duration::from_micros(500));
                continue;
            }
            if idle && last.as_ref() == Some(&now) {
                still += 1;
            } else {
                still = 0;
                last = Some(now);
            }
            std::thread::sleep(Duration::from_micros(500));
        }
    }

    /// Delivers the next message for `phone`: from the computer when
    /// `down`, else to it. Returns whether there was one.
    pub fn deliver(&mut self, phone: usize, down: bool) -> bool {
        if down {
            let next = self.wire.borrow_mut().links[phone].down.pop_front();
            let Some(next) = next else { return false };
            if let Down::Ack { up } = next {
                let mut wire = self.wire.borrow_mut();
                let link = &mut wire.links[phone];
                link.outbox.taken(up);
                link.outbox.store(link.dir.path()).unwrap();
                return true;
            }
            let seq = next.seq();
            let device = &mut self.phones[phone];
            let mut persist_class_a = false;
            // What the phone asks back, as `remote` answers a heartbeat
            // and the computer's anti-entropy replies.
            let mut asks = Vec::new();
            for update in remote::updates(next) {
                if matches!(
                    update,
                    HostUpdate::Snapshot(_) | HostUpdate::ClassADelta(_)
                ) {
                    persist_class_a = true;
                }
                match update {
                    HostUpdate::RootHeartbeat(root) => asks.extend(
                        device.workspace.read_with(&device.cx, |ws, _| {
                            ws.heartbeat_asks(&root)
                        }),
                    ),
                    HostUpdate::MerkleReply { domain, answers } => {
                        asks.extend(device.workspace.update(
                            &mut device.cx,
                            |ws, cx| {
                                ws.take_merkle_reply(domain, &answers, cx).0
                            },
                        ));
                    }
                    HostUpdate::MerklePut {
                        domain,
                        entries,
                        deleted,
                    } => device.workspace.update(&mut device.cx, |ws, cx| {
                        ws.take_merkle_put(domain, entries, &deleted, cx)
                    }),
                    update => device
                        .workspace
                        .update(&mut device.cx, |ws, cx| ws.apply(update, cx)),
                }
            }
            for ask in asks {
                self.send_up(phone, &ask);
            }
            let device = &mut self.phones[phone];
            device.cx.run_until_parked();
            if persist_class_a {
                let persisted = device
                    .workspace
                    .read_with(&device.cx, |ws, _| ws.persisted_class_a());
                save_class_a(
                    self.wire.borrow().links[phone].dir.path(),
                    &persisted,
                );
            }
            let mut wire = self.wire.borrow_mut();
            let cursor = seq.map(|seq| wire.feed.cursor(seq));
            wire.links[phone].last = cursor;
        } else {
            let next = self.wire.borrow_mut().links[phone].up.pop_front();
            let (id, body) = match next {
                Some(Up::Up { id, body }) => (id, body),
                // Read-only asks are taken as they come, never acked.
                Some(Up::Ephemeral { body }) => {
                    self.take(phone, body);
                    return true;
                }
                None => return false,
            };
            // Taken once, and answered each time, as the server does.
            let taken = {
                let mut wire = self.wire.borrow_mut();
                let link = &mut wire.links[phone];
                link.down.push_back(Down::Ack { up: id });
                let new = link.taken.is_none_or(|last| id > last);
                if new {
                    link.taken = Some(id);
                    link.last_taken = Some((id, body.clone()));
                }
                new
            };
            if !taken {
                return true;
            }
            self.take(phone, body);
        }
        true
    }

    /// The computer takes what phone `phone` sent, as the mirror does:
    /// an event goes to the host, and an anti-entropy ask is answered to
    /// that phone alone.
    pub fn take(&mut self, phone: usize, body: heiko_remote::Payload) {
        match mirror::from_phone(body.into_vec()) {
            Some(PhoneUp::Event(event)) => {
                let computer = &mut self.computer;
                computer
                    .workspace
                    .update(&mut computer.cx, |_, cx| cx.emit(event));
            }
            Some(up) => {
                let device = device_name(phone);
                let computer = &mut self.computer;
                let answer =
                    computer.workspace.update(&mut computer.cx, |ws, cx| {
                        mirror::answer_phone(ws, &device, up, cx)
                    });
                if let Some(body) = answer.and_then(mirror::to_phones_owned) {
                    let mut wire = self.wire.borrow_mut();
                    let link = &mut wire.links[phone];
                    if link.conn.is_some() {
                        link.down.push_back(Down::Transient {
                            body: heiko_remote::Payload::new(body),
                        });
                    }
                }
            }
            None => {}
        }
        self.host_settles();
    }

    /// Phone `phone` sends `up` as `remote` does: a read-only ask on the
    /// connection only, anything else kept in its outbox until taken.
    fn send_up(&mut self, phone: usize, up: &PhoneUp) {
        let Some(body) = remote::to_computer(up) else {
            return;
        };
        let mut wire = self.wire.borrow_mut();
        let link = &mut wire.links[phone];
        if up.is_ephemeral() {
            if link.conn.is_some() {
                link.up.push_back(Up::Ephemeral { body });
            }
            return;
        }
        let request = link.outbox.push(body);
        link.outbox.store(link.dir.path()).unwrap();
        if link.conn.is_some() {
            link.up.push_back(request);
        }
    }

    /// The computer's heartbeat reaches phone `phone`'s way: its roots
    /// for that phone, sent as the mirror sends them, lost if the phone
    /// is not connected.
    pub fn heartbeat(&mut self, phone: usize) {
        let device = device_name(phone);
        let root = self
            .computer
            .workspace
            .read_with(&self.computer.cx, |ws, _| {
                ws.root_digests_for_phones(std::slice::from_ref(&device))
            });
        let Some((_, root)) = root.into_iter().next() else {
            return;
        };
        let Some(body) =
            mirror::to_phones_owned(HostUpdate::RootHeartbeat(root))
        else {
            return;
        };
        let mut wire = self.wire.borrow_mut();
        let link = &mut wire.links[phone];
        if link.conn.is_some() {
            link.down.push_back(Down::Transient {
                body: heiko_remote::Payload::new(body),
            });
        }
    }

    /// Once everything settled, a heartbeat finds nothing to ask: every
    /// phone's roots are the computer's for it, Class A and Class B, so
    /// anti-entropy is quiet rather than repairing on every beat.
    pub fn assert_quiet(&mut self) {
        for phone in 0..self.phones.len() {
            let device = device_name(phone);
            let root = self
                .computer
                .workspace
                .read_with(&self.computer.cx, |ws, _| {
                    ws.root_digests_for_phones(std::slice::from_ref(&device))
                })
                .into_iter()
                .next()
                .map(|(_, root)| root)
                .unwrap();
            let device = &mut self.phones[phone];
            let asks = device
                .workspace
                .read_with(&device.cx, |ws, _| ws.heartbeat_asks(&root));
            assert!(
                asks.is_empty(),
                "phone {phone} would still ask {} things after settling",
                asks.len()
            );
        }
    }

    /// The computer sends the snapshot `phone` waits for.
    pub fn send_snapshot(&mut self, phone: usize) {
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
    pub fn settle(&mut self) {
        self.host_settles();
        loop {
            let mut moved = false;
            for phone in 0..self.phones.len() {
                let (conn, waiting) = {
                    let wire = self.wire.borrow();
                    let link = &wire.links[phone];
                    (link.conn, link.waiting)
                };
                if conn.is_none() {
                    self.wire.borrow_mut().connect(phone);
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
            }
            if !moved {
                break;
            }
            self.host_settles();
        }
        assert!(self.wire.borrow().settled());
    }

    /// The person's message to `run`, typed on `who`.
    pub fn say_to(&mut self, who: Who, run: &RunId, text: String) {
        let device = self.device(who);
        device.workspace.update(&mut device.cx, |ws, cx| {
            ws.navigate(Route::Run(run.clone()), cx);
            ws.submit_prompt(text, cx);
        });
        device.cx.run_until_parked();
    }

    pub fn after_action(&mut self, who: Who) {
        if let Who::Computer = who {
            self.host_settles();
        }
    }

    /// heiko closes and starts again on what it left on disk: every
    /// phone's connection goes with it, and its feed numbers anew. Runs
    /// it cut off stay cut off; the test answers none of their requests.
    pub fn restart(&mut self) {
        assert_eq!(self.disk.keep, Keep::Disk, "a store in memory is lost");
        let shown = self.computer.runs().len();
        for phone in 0..self.phones.len() {
            self.wire.borrow_mut().drop_phone(phone);
        }
        self.restarts += 1;
        self.wire.borrow_mut().feed = feed(self.restarts);
        self.host.detach();
        self.computer.cx.update(|window, _| window.remove_window());
        self.computer.cx.run_until_parked();
        // The cut runs' requests go unanswered with the host they were
        // made of; what the model heard stays heard.
        self.gate = Gate {
            heard: self.gate.heard.clone(),
            ..Gate::default()
        };
        let (host, computer) = computer(
            &self.app,
            &self.disk,
            &self.gate,
            &self.wire,
            &self.asked_top_level,
        );
        let old = std::mem::replace(&mut self.host, host);
        self.computer = computer;
        drop(old);
        // The window shows the stored runs once the host has read them.
        let deadline = Instant::now() + SETTLE;
        while self.computer.runs().len() < shown && Instant::now() < deadline {
            self.host_settles();
        }
        self.host_settles();
    }
}

/// What the person and the host do with projects (ADR 0075), on any
/// device, and what must hold of them everywhere.
impl Net {
    /// heiko has no top-level run nobody asked for: no more than the new
    /// runs that reached it and the chats a plugin asked for. A run heiko
    /// made on its own (a repository's "main" run, ADR 0076), or made
    /// twice by a race on first use, breaks it.
    pub fn assert_no_run_nobody_asked_for(&mut self) {
        let views = self.host.block_on(self.host.history()).unwrap();
        let top_level: Vec<String> = views
            .iter()
            .filter(|view| view.origin == heiko_ui_remote::view::Origin::Root)
            .map(|view| format!("{} {:?}", view.id.0, view.title))
            .collect();
        assert!(
            top_level.len() <= self.asked_top_level.get(),
            "{} top-level runs, {} asked for: {top_level:?}",
            top_level.len(),
            self.asked_top_level.get()
        );
    }

    /// A plugin asked for a chat of its own (`heiko.cmd.chats.start`, as
    /// an issue's dispatch does): a top-level run somebody asked for.
    pub fn plugin_started_a_chat(&self) {
        self.asked_top_level.set(self.asked_top_level.get() + 1);
    }

    /// A top-level chat of `repo`'s project, made the first time it is
    /// asked for, as a plugin asks for one
    /// ([`heiko_ui_plugin::Conversations::chat`]), once every device has
    /// it; the same one after, while it takes messages.
    pub fn main_of(&mut self, repo: &str) -> RunId {
        let conversations = self.host.conversations();
        let (repo, known) = (repo.to_owned(), self.mains.get(repo).cloned());
        let asked = {
            let repo = repo.clone();
            std::thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .block_on(
                        conversations
                            .chat(&repo, known.as_ref().map(|run| &*run.0)),
                    )
            })
        };
        let deadline = Instant::now() + SETTLE;
        while !asked.is_finished() {
            assert!(Instant::now() < deadline, "no chat for {repo}");
            self.computer.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        let main = RunId(asked.join().unwrap().unwrap().as_str().into());
        if self.mains.get(&repo) != Some(&main) {
            self.asked_top_level.set(self.asked_top_level.get() + 1);
        }
        self.mains.insert(repo, main.clone());
        self.settle();
        main
    }

    /// The catalog `who` shows.
    pub fn catalog_on(&mut self, who: Who) -> Catalog {
        let device = self.device(who);
        device
            .workspace
            .read_with(&device.cx, |ws, _| ws.catalog().clone())
    }

    /// `who` hides the project `id`.
    pub fn hide_project(&mut self, who: Who, id: &ProjectId) {
        let device = self.device(who);
        device
            .workspace
            .update(&mut device.cx, |ws, cx| ws.remove_project(id, cx));
        device.cx.run_until_parked();
        self.after_action(who);
    }

    /// `who` gives the project `id` the name `name`.
    pub fn rename_project(&mut self, who: Who, id: &ProjectId, name: &str) {
        let device = self.device(who);
        device
            .workspace
            .update(&mut device.cx, |ws, cx| ws.rename_project(id, name, cx));
        device.cx.run_until_parked();
        self.after_action(who);
    }

    /// `who` removes the repository `name` from its project.
    pub fn remove_repo(&mut self, who: Who, name: &str) {
        let device = self.device(who);
        device
            .workspace
            .update(&mut device.cx, |ws, cx| ws.remove_repo(name, cx));
        device.cx.run_until_parked();
        self.after_action(who);
    }

    /// `who` starts a chat with `text` in the project `id`, at home in
    /// its repository `repo`.
    pub fn new_chat_in(
        &mut self,
        who: Who,
        id: &ProjectId,
        _repo: &str,
        text: String,
    ) {
        let device = self.device(who);
        device
            .workspace
            .update_in(&mut device.cx, |ws, window, cx| {
                ws.new_run_in(id, window, cx);
                ws.submit_prompt(text, cx);
            });
        device.cx.run_until_parked();
        self.after_action(who);
    }

    /// The host moves the repository `repo` to the project `to`, and
    /// sends the catalog it has then. Says whether it moved.
    pub fn host_moves(&mut self, repo: &str, to: &ProjectId) -> bool {
        let moved = self.host.block_on(self.host.move_repo(repo, to)).is_ok();
        self.host.catalog_changed();
        self.host_settles();
        moved
    }

    /// On every device, every repository is in exactly one project, a
    /// project's runs are its repositories' and what is hidden is
    /// History's alone; and the computer shows the projects the host
    /// lists, as it lists them.
    pub fn assert_projects(&mut self) {
        let computer = &mut self.computer;
        computer
            .workspace
            .read_with(&computer.cx, |ws, _| assert_projects_hold(ws));
        for phone in &mut self.phones {
            phone
                .workspace
                .read_with(&phone.cx, |ws, _| assert_projects_hold(ws));
        }
        let listed = self.host.block_on(self.host.catalog());
        let shown = self.catalog_on(Who::Computer);
        assert_eq!(
            projects::listing(&shown),
            projects::listing(&listed),
            "the computer shows other projects than the host lists"
        );
    }
}

impl Net {
    /// Phone `phone`'s app closes and opens again: its durable `Outbox`
    /// (`outbox.cbor`) and Class A CRDT + monotonic HLC (`class_a.cbor`)
    /// reload from disk, while its simulated wall clock moves to `after`.
    pub fn restart_phone(&mut self, phone: usize, after: u64) {
        self.wire.borrow_mut().drop_phone(phone);
        {
            let mut wire = self.wire.borrow_mut();
            let link = &mut wire.links[phone];
            link.outbox = Outbox::load(link.dir.path());
            link.clock = Some(after);
            link.last = None;
            link.last_taken = None;
        }
        self.phones[phone]
            .cx
            .update(|window, _| window.remove_window());
        self.phones[phone] = self::phone(&self.app, &self.wire, phone);
    }
}

/// The computer's window over a host started on `disk`: what the host
/// applies goes out, as the mirror sends it.
fn computer(
    app: &TestAppContext,
    disk: &Disk,
    gate: &Gate,
    wire: &Rc<RefCell<Wire>>,
    asked_top_level: &Rc<std::cell::Cell<usize>>,
) -> (Arc<Host>, Device) {
    let (host, events) = disk.start(gate);
    let catalog = host.block_on(host.catalog());
    let mut cx = app.clone();
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", Vec::new(), catalog, window, cx)
    });
    let workspace = window.root(&mut cx).unwrap();
    let mut computer_cx = VisualTestContext::from_window(window.into(), &cx);
    let host = computer_cx.update(|_, cx| host.attach(&workspace, events, cx));
    let out = wire.clone();
    let asked = asked_top_level.clone();
    computer_cx.update(|_, cx| {
        workspace.update(cx, |ws, _| ws.set_mirrored(true));
        // Every new run the host is asked for, from this window or a
        // phone's, as it reaches the computer.
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            if matches!(event, WorkspaceEvent::NewRun { .. }) {
                asked.set(asked.get() + 1);
            }
        })
        .detach();
        cx.subscribe(&workspace, move |_, update, _| {
            if let Some(body) = mirror::to_phones(update) {
                out.borrow_mut().broadcast(heiko_remote::Payload::new(body));
            }
        })
        .detach();
    });
    let computer = Device {
        workspace,
        cx: computer_cx,
    };
    (host, computer)
}

/// Phone `phone`'s window: what the person asks for goes up, as `remote`
/// sends it, now if connected, and kept until taken.
fn phone(
    app: &TestAppContext,
    wire: &Rc<RefCell<Wire>>,
    phone: usize,
) -> Device {
    let mut cx = app.clone();
    let window = cx.add_window(|window, cx| {
        Workspace::new("phone", Vec::new(), Default::default(), window, cx)
    });
    let workspace = window.root(&mut cx).unwrap();
    let mut phone_cx = VisualTestContext::from_window(window.into(), &cx);
    let up = wire.clone();
    let (persisted, clock) = {
        let wire = wire.borrow();
        let link = &wire.links[phone];
        (load_class_a(link.dir.path()), link.clock)
    };
    phone_cx.update(|_, cx| {
        workspace.update(cx, |ws, cx| {
            ws.restore_class_a(persisted, cx);
            ws.set_clock(
                clock.map(|ts| Rc::new(move || ts) as Rc<dyn Fn() -> u64>),
            );
        });
        cx.subscribe(&workspace, move |ws, event: &WorkspaceEvent, cx| {
            if !event.from_phone() {
                return;
            }
            let persisted = event
                .class_a_stamp()
                .map(|_| ws.read(cx).persisted_class_a());
            let Some(body) =
                remote::to_computer(&PhoneUp::Event(event.clone()))
            else {
                return;
            };
            let mut wire = up.borrow_mut();
            let link = &mut wire.links[phone];
            if let Some(persisted) = persisted {
                save_class_a(link.dir.path(), &persisted);
            }
            let request = link.outbox.push(body);
            link.outbox.store(link.dir.path()).unwrap();
            if link.conn.is_some() {
                link.up.push_back(request);
            }
        })
        .detach();
    });
    wire.borrow_mut().connect(phone);
    Device {
        workspace,
        cx: phone_cx,
    }
}

/// The phone's Class A state from `dir`, reopened under a fresh replica
/// id as `remote::connect` does.
fn load_class_a(dir: &std::path::Path) -> PersistedClassA {
    std::fs::read(dir.join("class_a.cbor"))
        .ok()
        .and_then(|bytes| heiko_crdt::canonical::decode(&bytes).ok())
        .map_or_else(
            || PersistedClassA::new(heiko_crdt::ReplicaId::random()),
            PersistedClassA::reopened,
        )
}

/// The device name phone `phone` has on the computer.
fn device_name(phone: usize) -> String {
    format!("phone-{phone}")
}

fn save_class_a(dir: &std::path::Path, persisted: &PersistedClassA) {
    let bytes = heiko_crdt::canonical::encode(persisted).unwrap();
    std::fs::write(dir.join("class_a.cbor"), bytes).unwrap();
}

/// One of `runs`, which are not empty.
pub fn pick(tc: &TestCase, runs: &[RunView]) -> RunId {
    let n = tc.draw(gs::integers().min_value(0).max_value(runs.len() - 1));
    runs[n].id.clone()
}

/// Fails with the first field `theirs` shows otherwise than `ours`;
/// `who` names whose it is.
pub fn assert_synced(who: &str, ours: &Synced, theirs: &Synced) {
    // A phone is sent everything without what computer-only plugins
    // keep (`HostUpdate::for_phones`): the two compare without it.
    let for_phones = |synced: &Synced| {
        let mut synced = synced.clone();
        synced.strip_for_phones();
        synced
    };
    let (ours, theirs) = (&for_phones(ours), &for_phones(theirs));
    if ours == theirs {
        return;
    }
    macro_rules! field {
        ($($name:ident),*) => {$(
            assert_eq!(
                theirs.$name, ours.$name,
                "{who} shows another `{}` than the computer",
                stringify!($name)
            );
        )*};
    }
    for (ours, their_run) in ours.runs.iter().zip(&theirs.runs) {
        assert_eq!(their_run, ours, "{who} shows the run otherwise");
    }
    field!(
        runs,
        catalog,
        queued,
        resuming,
        closed,
        kept_branch,
        proposed,
        pull_requests,
        branch_code,
        query_result,
        ui_state,
        crdt
    );
    unreachable!("Synced compared unequal with every field equal");
}
