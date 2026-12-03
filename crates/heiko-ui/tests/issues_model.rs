//! Every run works on an issue (ADR 0075): the host knows the issue as
//! an id on the run, and asks the plugin that keeps the project's
//! issues for the rest as a run starts.
//!
//! The model is a host with one repository and a plugin that keeps
//! issues in memory, under the person's and heiko's messages to the main
//! chat, new runs on a new issue or a named one, forks of the main chat,
//! and restarts. The plugin answers as the contract says, or as one that
//! breaks it would: another issue than the one named, or nothing.
//!
//! The laws, after every step:
//!
//! - the main chat is a conversation, not work: it never has an issue,
//!   whatever is said in it and by whom, and the plugin never hears it;
//! - the plugin hears of each run that started exactly once, with the
//!   issue it was started on, the run it is a fork of, what it was asked
//!   and where;
//! - a fork works on its parent's issue, whatever the plugin answers; a
//!   fork of the main chat, which has none, on the plugin's answer;
//! - a run started on an issue works on it when the plugin keeps to the
//!   contract, and on the plugin's answer otherwise; one the plugin says
//!   nothing of works on the issue it was started on, if any;
//! - while the plugin keeps to the contract, every run that started has
//!   an issue;
//! - the issue a run names is the same in its view, in the host and in
//!   history, and the same again after a restart.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    path::PathBuf,
    sync::{Mutex, Once},
    time::{Duration, Instant},
};

use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_agent::{agent::Agent, event::RunEvent, tool::RunId};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_plugin::{
    HostCx,
    HostHalf,
    Manifest,
    PluginInfo,
    ProjectCtx,
    ProjectId,
    RunCtx,
    RunLanded,
    RunStarted,
    UiPlugin,
};
use heiko_ui_remote::models::ModelChoice;
use heiko_vcs_host::{Checkout, Identity};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::common::LuauSettings as _;

const NAME: &str = "tracker";
const REPO: &str = "repo";
const WAIT: Duration = Duration::from_secs(60);

/// How the tracker answers a run that started.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, hegel::PrettyPrintable,
)]
enum Mode {
    /// As the contract says: the issue the run was started on, or a new
    /// one.
    #[default]
    Kept,
    /// A new issue, whatever the run was started on.
    Other,
    /// Nothing, as a plugin that keeps no issues.
    Nothing,
}

/// A run the tracker heard start: in which project, and what it
/// answered.
#[derive(Debug, Clone)]
struct Heard {
    project: ProjectId,
    started: RunStarted,
    answered: Option<String>,
}

/// What the tracker keeps, in memory: the process has one registry, and
/// a test one host at a time.
#[derive(Debug, Default)]
struct Book {
    mode: Mode,
    made: u32,
    started: Vec<Heard>,
    landed: Vec<(ProjectId, RunLanded)>,
}

static BOOK: Mutex<Book> = Mutex::new(Book {
    mode: Mode::Kept,
    made: 0,
    started: Vec::new(),
    landed: Vec::new(),
});

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A plugin that keeps issues, in memory.
struct Tracker;

impl UiPlugin for Tracker {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

struct TrackerHost;

impl HostHalf for TrackerHost {
    type Plugin = Tracker;
    type Host = ();

    async fn agent_plugins(
        &self,
        _: &(),
        _: &RunCtx,
        _: &(),
    ) -> anyhow::Result<Vec<Box<dyn heiko_agent::plugin::Plugin>>> {
        Ok(Vec::new())
    }

    async fn catalog(&self, _: &(), _: &HostCx, _: &()) -> PluginInfo {
        PluginInfo::default()
    }

    async fn run_started(
        &self,
        _: &(),
        project: &ProjectCtx,
        started: &RunStarted,
        _: &HostCx,
    ) -> Option<String> {
        let mut book = book();
        let named = match book.mode {
            Mode::Kept => started.issue.clone(),
            Mode::Other | Mode::Nothing => None,
        };
        let answered = match (book.mode, named) {
            (Mode::Nothing, _) => None,
            (_, Some(named)) => Some(named),
            (_, None) => {
                book.made += 1;
                Some(format!("is-{}", book.made))
            }
        };
        book.started.push(Heard {
            project: project.id.clone(),
            started: started.clone(),
            answered: answered.clone(),
        });
        answered
    }

    async fn run_landed(
        &self,
        _: &(),
        project: &ProjectCtx,
        landed: &RunLanded,
        _: &HostCx,
    ) {
        book().landed.push((project.id.clone(), landed.clone()));
    }
}

/// The app's plugins and the tracker: a process has one registry.
fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        heiko_ui_remote::plugins::install(
            heiko::plugins().with(Tracker).host(TrackerHost),
        )
    });
}

/// What outlives a host: its store, repository list and checkout.
struct Disk {
    dir: tempfile::TempDir,
    _src: tempfile::TempDir,
    checkout: Checkout,
}

impl Disk {
    fn new() -> Self {
        let src = tempfile::tempdir().unwrap();
        git(src.path(), &["init", "--quiet"]);
        std::fs::write(src.path().join("README.md"), "hello\n").unwrap();
        git(src.path(), &["add", "README.md"]);
        git(src.path(), &["commit", "--quiet", "-m", "first"]);
        let dir = tempfile::tempdir().unwrap();
        let checkout = heiko_vcs_host::CheckoutRepo::import(
            src.path().to_str().unwrap(),
            dir.path().join("p"),
            Identity::default(),
        )
        .map(Checkout::from)
        .unwrap();
        Self {
            dir,
            _src: src,
            checkout,
        }
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join("runs.db")
    }

    /// A host started on what is on disk, as heiko starts, on `agent`.
    fn start(&self, agent: Agent) -> (Host, UnboundedReceiver<RunEvent>) {
        install();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime
            .block_on(heiko_store_sqlite::open(self.db()))
            .unwrap();
        let root = self.dir.path();
        // The tracker alone keeps issues here: the Luau plugin that does
        // is off, with those shipped off.
        let mut off = runtime
            .block_on(heiko_luau_plugins_host::built_in::default_disabled())
            .unwrap();
        off.insert(heiko_luau_plugins::names::ISSUES.to_owned());
        let disabled = root
            .join("plugins")
            .join(heiko_luau_plugins::NAME)
            .join("disabled.json");
        std::fs::create_dir_all(disabled.parent().unwrap()).unwrap();
        std::fs::write(disabled, serde_json::to_string(&off).unwrap())
            .unwrap();
        // heiko lists only repositories from GitHub, as this one stands
        // for: so the list keeps its main chat across starts.
        let list = root.join("projects.json");
        if let Ok(text) = std::fs::read_to_string(&list) {
            let mut saved: serde_json::Value =
                serde_json::from_str(&text).unwrap();
            for repo in saved["repos"].as_array_mut().into_iter().flatten() {
                repo["forge"] = serde_json::json!("owner/repo");
            }
            std::fs::write(&list, saved.to_string()).unwrap();
        }
        let config = HostConfig {
            credentials: Credentials::new(root.join("config")),
            model: Some("gpt-6-luna".into()),
            store: self.db(),
            repos: root.join("repos"),
            settings: root.join("models.json"),
            project_list: root.join("projects.json"),
            home: Some(root.join("home")),
            services: Default::default(),
        };
        let (host, events) = Host::with_agent(runtime, agent, store, config);
        // Memory's pass after each run asks the model once more: these
        // scripts answer only the requests they write.
        let host = host.with_luau_settings(
            heiko_luau_plugins::names::MEMORY,
            serde_json::json!({ "after_each_run": false }),
        );
        (
            host.with_repository(
                REPO,
                std::sync::Arc::new(heiko_vcs_host::JjRepository::new(
                    self.checkout.clone(),
                    Identity::default(),
                )),
            ),
            events,
        )
    }
}

/// Waits for `run`'s turn to end.
fn wait_until_done(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    run: &RunId,
) {
    let deadline = Instant::now() + WAIT;
    let mut ended = false;
    while !ended || host.is_running(run) {
        assert!(Instant::now() < deadline, "{} did not end", run.0);
        match events.try_recv() {
            Ok(RunEvent::RunEnd { run: over, .. }) => ended |= over == *run,
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

/// Who writes to the main chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, hegel::PrettyPrintable)]
enum Writer {
    Person,
    /// heiko, with a message of its own.
    Heiko,
}

/// A run the model knows: the issue it works on, and how often the
/// plugin was to hear it start.
#[derive(Debug, Clone)]
struct Known {
    id: RunId,
    issue: Option<String>,
    heard: usize,
}

/// A host, and what the model says of its runs.
struct Hosts {
    disk: Disk,
    llm: ScriptedModel,
    host: Option<Host>,
    events: Option<UnboundedReceiver<RunEvent>>,
    /// The main chat: never an issue, never heard.
    main: Known,
    /// Whether the main chat has a turn to fork from.
    main_spoke: bool,
    chats: Vec<Known>,
    said: u32,
}

impl Hosts {
    fn new() -> Self {
        *book() = Book::default();
        let disk = Disk::new();
        let llm = ScriptedModel::new();
        let (host, events) =
            disk.start(Agent::new(llm.clone()).name("coder"));
        let main = host.block_on(host.main_of(REPO)).unwrap();
        Self {
            disk,
            llm,
            host: Some(host),
            events: Some(events),
            main: Known {
                id: main,
                issue: None,
                heard: 0,
            },
            main_spoke: false,
            chats: Vec::new(),
            said: 0,
        }
    }

    fn host(&self) -> &Host {
        self.host.as_ref().expect("a host is started")
    }

    fn wait(&mut self, run: &RunId) {
        let host = self.host.as_ref().expect("a host is started");
        let events = self.events.as_mut().expect("a host is started");
        wait_until_done(host, events, run);
    }

    /// What the next message says, and no other does.
    fn words(&mut self) -> String {
        self.said += 1;
        format!("Do the thing, part {}.", self.said)
    }

    /// The last run the plugin heard start, which must be `run`.
    fn last_heard(&self, run: &RunId) -> Heard {
        let book = book();
        let heard = book.started.last().expect("the plugin heard a run");
        assert_eq!(&heard.started.run, run, "{:?}", book.started);
        heard.clone()
    }

    /// `who` writes `text` to the main chat, which writes a file and
    /// commits it: a turn to fork from. No plugin hears of it, and it
    /// gets no issue, however the plugin answers.
    fn write_to_main(&mut self, mode: Mode, who: Writer, text: &str) {
        book().mode = mode;
        let heard = book().started.len();
        self.said += 1;
        let file = format!("main-{}.txt", self.said);
        let write = serde_json::json!({ "path": file, "content": "x\n" });
        let commit = serde_json::json!({ "message": format!("feat: {file}") });
        let _ = self
            .llm
            .clone()
            .turn(|t| t.tool_call("write", write))
            .turn(|t| t.tool_call("vcs_commit", commit))
            .turn(|t| t.text("done"));
        let main = self.main.id.clone();
        let host = self.host();
        let choice = ModelChoice::default();
        match who {
            Writer::Person => {
                host.block_on(host.resume(&main, text, &choice))
            }
            Writer::Heiko => {
                host.block_on(host.resume_by_heiko(&main, text, &choice))
            }
        }
        .unwrap();
        self.wait(&main);
        self.main_spoke = true;
        assert_eq!(book().started.len(), heard, "no plugin hears it");
        let host = self.host();
        assert_eq!(host.block_on(host.issue_of(&main)), None);
    }

    /// The person writes to the main chat.
    fn say_to_main(&mut self, mode: Mode) {
        let text = self.words();
        self.write_to_main(mode, Writer::Person, &text);
    }

    /// A new run, on `given` or a new issue.
    fn start_run(&mut self, mode: Mode, given: Option<String>) {
        book().mode = mode;
        let text = self.words();
        let _ = self.llm.clone().turn(|t| t.text("done"));
        let host = self.host();
        let view = host
            .block_on(host.start_on(
                text.as_str(),
                &ModelChoice::default(),
                REPO,
                given.clone(),
            ))
            .unwrap();
        self.wait(&view.id);
        let heard = self.last_heard(&view.id);
        assert_eq!(
            heard.started,
            RunStarted {
                run: view.id.clone(),
                issue: given.clone(),
                parent: None,
                text,
                repo: REPO.to_owned(),
            }
        );
        // The plugin's answer, else what it was started on.
        let issue = heard.answered.or(given.clone());
        if mode == Mode::Kept {
            assert!(issue.is_some(), "a run that started has an issue");
            if given.is_some() {
                assert_eq!(issue, given, "it works on the issue it named");
            }
        }
        assert_eq!(view.issue, issue, "the view it starts with says so");
        self.chats.push(Known {
            id: view.id,
            issue,
            heard: 1,
        });
    }

    /// The person forks the main chat.
    fn fork_main(&mut self, mode: Mode) {
        book().mode = mode;
        let text = self.words();
        let main = self.main.id.clone();
        if !self.main_spoke {
            // Nothing to fork from: no run starts, and no plugin hears.
            let heard = book().started.len();
            let host = self.host();
            let refused = host.block_on(host.fork(
                &main,
                None,
                text.as_str(),
                &ModelChoice::default(),
            ));
            assert!(refused.is_err());
            assert_eq!(book().started.len(), heard);
            return;
        }
        let _ = self.llm.clone().turn(|t| t.text("done"));
        let host = self.host();
        let view = host
            .block_on(host.fork(
                &main,
                None,
                text.as_str(),
                &ModelChoice::default(),
            ))
            .unwrap();
        self.wait(&view.id);
        let heard = self.last_heard(&view.id);
        assert_eq!(
            heard.started,
            RunStarted {
                run: view.id.clone(),
                issue: None,
                parent: Some(main),
                text,
                repo: REPO.to_owned(),
            }
        );
        // The main chat has no issue to give it: the plugin's answer, a
        // new one when it keeps to the contract.
        let issue = heard.answered;
        if mode != Mode::Nothing {
            assert!(issue.is_some(), "a fork of the main chat has an issue");
        }
        assert_eq!(view.issue, issue, "the view it starts with says so");
        self.chats.push(Known {
            id: view.id,
            issue,
            heard: 1,
        });
    }

    /// heiko closes and starts again.
    fn restart(&mut self) {
        drop(self.events.take());
        drop(self.host.take());
        let (host, events) =
            self.disk.start(Agent::new(self.llm.clone()).name("coder"));
        let main = host.block_on(host.main_of(REPO)).unwrap();
        assert_eq!(main, self.main.id, "the main chat is the same");
        self.host = Some(host);
        self.events = Some(events);
    }

    /// The host has the issue of each run the model does, in every place
    /// it says it, and the plugin heard each start as often as it should.
    fn check(&self) {
        let host = self.host();
        let history = host.block_on(host.history()).unwrap();
        let book = book();
        for known in std::iter::once(&self.main).chain(&self.chats) {
            let id = &known.id;
            assert_eq!(
                host.block_on(host.issue_of(id)),
                known.issue,
                "{}'s issue, as the host has it",
                id.0
            );
            let view = history
                .iter()
                .find(|view| &view.id == id)
                .unwrap_or_else(|| panic!("{} is not in history", id.0));
            assert_eq!(view.issue, known.issue, "{}'s issue, stored", id.0);
            assert_eq!(view.info().issue, known.issue);
            let heard: Vec<&Heard> = book
                .started
                .iter()
                .filter(|heard| &heard.started.run == id)
                .collect();
            assert_eq!(heard.len(), known.heard, "{}: {heard:?}", id.0);
            for heard in heard {
                assert_eq!(heard.project, view.project, "in its project");
            }
        }
        assert_eq!(self.main.issue, None, "the main chat has no issue");
        assert_eq!(
            book.started.len(),
            self.main.heard + self.chats.len(),
            "the plugin heard no other run start"
        );
        self.llm.assert_exhausted();
    }

    /// An issue for a new run to name: one a run works on, or one no
    /// plugin made.
    fn draw_issue(&self, tc: &TestCase) -> Option<String> {
        let mut known: Vec<Option<String>> = std::iter::once(&self.main)
            .chain(&self.chats)
            .filter_map(|known| known.issue.clone())
            .map(Some)
            .collect();
        known.push(Some("is-elsewhere".to_owned()));
        known.push(None);
        known.push(None);
        tc.draw(gs::sampled_from(known))
    }
}

/// Mostly as the contract says.
fn draw_mode(tc: &TestCase) -> Mode {
    tc.draw(gs::sampled_from(vec![
        Mode::Kept,
        Mode::Kept,
        Mode::Kept,
        Mode::Other,
        Mode::Nothing,
    ]))
}

#[hegel::state_machine]
impl Hosts {
    #[rule(weight = 3)]
    fn someone_writes_to_main(&mut self, tc: TestCase) {
        let mode = draw_mode(&tc);
        let who = tc.draw(gs::sampled_from(vec![
            Writer::Person,
            Writer::Person,
            Writer::Heiko,
        ]));
        let text = self.words();
        self.write_to_main(mode, who, &text);
    }

    #[rule(weight = 4)]
    fn a_run_starts(&mut self, tc: TestCase) {
        let mode = draw_mode(&tc);
        let given = self.draw_issue(&tc);
        self.start_run(mode, given);
    }

    #[rule(weight = 3)]
    fn the_person_forks_main(&mut self, tc: TestCase) {
        let mode = draw_mode(&tc);
        self.fork_main(mode);
    }

    #[rule(weight = 2)]
    fn close_and_start_again(&mut self, _tc: TestCase) {
        self.restart();
    }

    #[invariant]
    fn every_run_names_its_issue(&mut self, _tc: TestCase) {
        self.check();
    }
}

fn run(tc: TestCase, steps: i64) {
    let hosts = Hosts::new();
    hosts.check();
    hegel::stateful::machine(hosts).steps(steps).run(tc);
}

#[hegel::test(test_cases = 10, suppress_health_check = [HealthCheck::TooSlow])]
fn every_run_works_on_one_issue(tc: TestCase) {
    run(tc, 12);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn every_run_works_on_one_issue_nightly(tc: TestCase) {
    run(tc, 30);
}

/// The whole of it once, by hand, with a plugin that keeps to the
/// contract: the main chat gets no issue at its messages; a new run gets
/// a new issue, or the one it names; a fork of the main chat a new one;
/// and each names the same issue after a restart, when no plugin hears
/// of them again.
#[test]
fn runs_name_their_issues_across_a_restart() {
    let mut hosts = Hosts::new();
    hosts.check();
    hosts.say_to_main(Mode::Kept);
    hosts.say_to_main(Mode::Kept);
    assert_eq!((hosts.main.issue.clone(), book().started.len()), (None, 0));
    hosts.start_run(Mode::Kept, None);
    hosts.start_run(Mode::Kept, Some("is-1".into()));
    hosts.start_run(Mode::Kept, Some("is-elsewhere".into()));
    hosts.fork_main(Mode::Kept);
    let issues = |hosts: &Hosts| -> Vec<Option<String>> {
        hosts.chats.iter().map(|chat| chat.issue.clone()).collect()
    };
    let some = |id: &str| Some(id.to_owned());
    assert_eq!(
        issues(&hosts),
        [some("is-1"), some("is-1"), some("is-elsewhere"), some("is-2")]
    );
    hosts.check();
    hosts.restart();
    hosts.check();
    hosts.say_to_main(Mode::Kept);
    hosts.fork_main(Mode::Kept);
    assert_eq!(hosts.chats.last().unwrap().issue, some("is-3"));
    hosts.check();
    assert_eq!(book().started.len(), 5);
}

/// The case the person found: their first message in the project's main
/// chat made it an issue, titled with the message. The main chat is a
/// conversation: no plugin hears of it, and it has no issue, now, in
/// history, at heiko's own message, or after a restart.
#[test]
fn the_first_message_in_the_main_chat_makes_no_issue() {
    let mut hosts = Hosts::new();
    hosts.write_to_main(
        Mode::Kept,
        Writer::Person,
        "Hey, I want you to do an audit of the last 24h of changes.",
    );
    assert!(book().started.is_empty(), "{:?}", book().started);
    hosts.check();
    hosts.write_to_main(Mode::Kept, Writer::Heiko, "The landing finished.");
    hosts.check();
    hosts.restart();
    hosts.write_to_main(Mode::Kept, Writer::Person, "And the day before?");
    hosts.check();
    assert!(book().started.is_empty());
}

/// A fork of the main chat, which has no issue to give it, works on the
/// plugin's answer: a new issue, or none from a plugin that keeps none.
/// A run the plugin answers another issue for than the one it named
/// works on the plugin's: the plugin keeps the issues.
#[test]
fn a_fork_of_the_main_chat_works_on_the_plugins_answer() {
    let mut hosts = Hosts::new();
    hosts.say_to_main(Mode::Kept);
    hosts.fork_main(Mode::Other);
    assert_eq!(hosts.chats[0].issue.as_deref(), Some("is-1"));
    hosts.fork_main(Mode::Nothing);
    assert_eq!(hosts.chats[1].issue, None);
    hosts.start_run(Mode::Other, Some("is-1".into()));
    assert_eq!(hosts.chats[2].issue.as_deref(), Some("is-2"));
    hosts.check();
    hosts.restart();
    hosts.check();
}

/// With no plugin that keeps issues, a run works on the issue it was
/// started on, or on none.
#[test]
fn a_run_no_plugin_answers_for_keeps_the_issue_it_was_started_on() {
    let mut hosts = Hosts::new();
    hosts.say_to_main(Mode::Nothing);
    hosts.start_run(Mode::Nothing, None);
    hosts.start_run(Mode::Nothing, Some("is-7a20".into()));
    hosts.fork_main(Mode::Nothing);
    let issues: Vec<Option<&str>> =
        hosts.chats.iter().map(|chat| chat.issue.as_deref()).collect();
    assert_eq!(issues, [None, Some("is-7a20"), None]);
    hosts.check();
    hosts.restart();
    hosts.check();
    hosts.say_to_main(Mode::Kept);
    assert_eq!(hosts.main.issue, None);
    hosts.check();
}

/// A run that lands tells the plugins once, with the repository it
/// landed in, in its project.
#[test]
fn a_landing_tells_the_plugins_once() {
    let mut hosts = Hosts::new();
    book().mode = Mode::Kept;
    let write = serde_json::json!({ "path": "a.txt", "content": "x\n" });
    let commit = serde_json::json!({ "message": "feat: a.txt" });
    let _ = hosts
        .llm
        .clone()
        .turn(|t| t.tool_call("write", write))
        .turn(|t| t.tool_call("vcs_commit", commit))
        .turn(|t| t.text("done"));
    let host = hosts.host();
    let view = host
        .block_on(host.start("write a", &ModelChoice::default(), REPO))
        .unwrap();
    let run = view.id.clone();
    hosts.wait(&run);
    assert!(book().landed.is_empty());
    let host = hosts.host();
    let landed = host.block_on(host.land(&run)).unwrap();
    assert_eq!(landed.changes.len(), 1);
    let heard = book().landed.clone();
    assert_eq!(
        heard,
        [(
            view.project.clone(),
            RunLanded {
                run,
                repos: vec![REPO.to_owned()],
            }
        )]
    );
}

/// A sub-agent is the main chat's, which works on no issue: it works on
/// none either, and no plugin hears it start, now and after a restart.
#[test]
fn a_sub_agent_of_the_main_chat_works_on_no_issue() {
    *book() = Book::default();
    let disk = Disk::new();
    let main_llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("spawn", serde_json::json!({ "task": "look around" }))
        })
        .turn(|t| t.text("it looks around"));
    let child_llm = ScriptedModel::new().turn(|t| t.text("nothing to see"));
    let agent = || {
        Agent::new(crate::host::Routed {
            main: main_llm.clone(),
            child: child_llm.clone(),
        })
        .name("coder")
    };
    let (host, mut events) = disk.start(agent());
    let main = host.block_on(host.main_of(REPO)).unwrap();
    host.block_on(host.resume(&main, "hand it off", &ModelChoice::default()))
        .unwrap();
    // Both end: main without waiting, the sub-agent once it is done.
    let deadline = Instant::now() + WAIT;
    let mut ended = Vec::new();
    while ended.len() < 2 {
        assert!(Instant::now() < deadline, "only {ended:?} ended");
        match events.try_recv() {
            Ok(RunEvent::RunEnd { run, .. }) => ended.push(run),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    let child = ended.into_iter().find(|run| *run != main).unwrap();
    assert!(host.is_sub_agent(&child));
    let issues = |host: &Host| {
        let history = host.block_on(host.history()).unwrap();
        let stored = |run: &RunId| {
            let view = history.iter().find(|view| &view.id == run).unwrap();
            view.issue.clone()
        };
        [
            host.block_on(host.issue_of(&main)),
            host.block_on(host.issue_of(&child)),
            stored(&main),
            stored(&child),
        ]
    };
    assert_eq!(issues(&host), [None, None, None, None]);
    assert!(book().started.is_empty(), "the plugin hears neither");
    drop(events);
    drop(host);
    let (host, _events) = disk.start(agent());
    assert_eq!(issues(&host), [None, None, None, None]);
}
